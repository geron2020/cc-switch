//! 端到端测试：Codex `/v1/responses` 经真实 `ProxyServer` 走"百轮自动压缩"与
//! `previous_response_id` 快照还原。
//!
//! 用 axum 模拟一个方舟/星驰风格的 Responses 上游，记录收到的请求体。

#[cfg(test)]
mod tests {
    use crate::app_config::AppType;
    use crate::database::Database;
    use crate::provider::Provider;
    use crate::proxy::server::ProxyServer;
    use crate::proxy::types::ProxyConfig;
    use crate::test_support::TempUserHome;
    use axum::{
        body::Body,
        extract::State,
        http::{header, StatusCode},
        response::{IntoResponse, Response},
        routing::post,
        Json, Router,
    };
    use serde_json::{json, Value};
    use serial_test::serial;
    use std::sync::{Arc, Mutex};
    use tokio::net::TcpListener;

    #[derive(Clone, Debug)]
    struct CapturedRequest {
        path: String,
        headers: axum::http::HeaderMap,
        body: Value,
    }

    /// 模拟 Responses 上游：记录请求头与请求体；`stream=true` 回一条 `response.completed` SSE，
    /// 否则回普通 JSON。响应 id 固定为 `resp_e2e_1`。
    async fn mock_responses_upstream(
        State(captured): State<Arc<Mutex<Vec<CapturedRequest>>>>,
        req: axum::extract::Request,
    ) -> Response {
        let path = req.uri().path().to_string();
        let headers = req.headers().clone();
        let body_bytes = axum::body::to_bytes(req.into_body(), usize::MAX)
            .await
            .unwrap();
        let body: Value = serde_json::from_slice(&body_bytes).unwrap_or(json!({}));
        captured
            .lock()
            .unwrap()
            .push(CapturedRequest {
                path,
                headers,
                body: body.clone(),
            });

        let output = json!([{
            "type": "message",
            "role": "assistant",
            "content": [{"type": "output_text", "text": "done"}]
        }]);
        let stream = body.get("stream").and_then(Value::as_bool).unwrap_or(false);
        if stream {
            let completed = json!({
                "type": "response.completed",
                "response": {
                    "id": "resp_e2e_1",
                    "object": "response",
                    "status": "completed",
                    "output": output
                }
            });
            let sse = format!("event: response.completed\ndata: {completed}\n\n");
            Response::builder()
                .status(StatusCode::OK)
                .header(header::CONTENT_TYPE, "text/event-stream")
                .body(Body::from(sse))
                .unwrap()
        } else {
            Json(json!({
                "id": "resp_e2e_1",
                "object": "response",
                "status": "completed",
                "output": output
            }))
            .into_response()
        }
    }

    async fn start_mock_upstream() -> (String, Arc<Mutex<Vec<CapturedRequest>>>) {
        let captured = Arc::new(Mutex::new(Vec::new()));
        let app = Router::new()
            .route("/v1/responses", post(mock_responses_upstream))
            .route("/responses", post(mock_responses_upstream))
            .with_state(Arc::clone(&captured));

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        tokio::time::sleep(tokio::time::Duration::from_millis(50)).await;

        (format!("http://{addr}"), captured)
    }

    fn codex_provider(base_url: &str) -> Provider {
        Provider::with_id(
            "test-codex-compactor".to_string(),
            "Codex Compactor E2E".to_string(),
            json!({
                "auth": { "OPENAI_API_KEY": "sk-test-compactor" },
                "config": format!(
                    "model_provider = \"custom\"\nmodel = \"gpt-test\"\n\n[model_providers.custom]\nname = \"custom\"\nbase_url = \"{base_url}/v1\"\nwire_api = \"responses\"\n",
                ),
                "modelCatalog": { "models": [{ "model": "gpt-test" }] },
            }),
            None,
        )
    }

    fn make_responses_turns(count: usize) -> Value {
        let mut input = vec![
            json!({"type": "message", "role": "developer", "content": [{"type": "input_text", "text": "sys prompt"}]}),
            json!({"type": "message", "role": "user", "content": [{"type": "input_text", "text": "start task"}]}),
        ];
        for i in 1..=count {
            let call_id = format!("call_{i}");
            input.push(json!({"type": "reasoning", "summary": [{"type": "summary_text", "text": format!("step {i}")}]}));
            input.push(json!({"type": "function_call", "call_id": call_id, "name": "exec_command", "arguments": format!("{{\"cmd\":\"echo {i}\"}}")}));
            input.push(json!({"type": "function_call_output", "call_id": call_id, "output": format!("Output:\nok {i}")}));
        }
        json!({
            "model": "gpt-test",
            "prompt_cache_key": "sess-123",
            "stream": false,
            "input": input
        })
    }

    #[tokio::test]
    #[serial]
    async fn codex_responses_turn_compaction_and_previous_response_snapshot() {
        let home = TempUserHome::new();
        crate::settings::reload_settings().expect("reload settings");

        // 压缩器配置放临时目录：20 轮触发、保留最近 6 轮（并关掉图片压缩）。
        let compactor_dir = home.path().join("compactor-home");
        std::fs::create_dir_all(&compactor_dir).unwrap();
        std::fs::write(
            compactor_dir.join("config.json"),
            json!({"enabled": true, "maxTurns": 20, "keepRecentTurns": 6, "imageGuard": false})
                .to_string(),
        )
        .unwrap();
        std::env::set_var("XINGCHI_COMPACTOR_HOME", &compactor_dir);

        let (mock_base_url, captured) = start_mock_upstream().await;
        let db = Arc::new(Database::memory().unwrap());
        let provider = codex_provider(&mock_base_url);
        db.save_provider(&AppType::Codex, &provider).unwrap();
        db.set_current_provider(&AppType::Codex, &provider.id)
            .unwrap();

        let proxy = ProxyServer::new(
            ProxyConfig {
                listen_port: 0,
                enable_logging: false,
                ..ProxyConfig::default()
            },
            db.clone(),
            None,
        );
        let info = proxy.start().await.unwrap();
        tokio::time::sleep(tokio::time::Duration::from_millis(100)).await;
        let proxy_url = format!("http://127.0.0.1:{}", info.port);

        let client = reqwest::Client::new();

        // 1) 20 轮对话 → 触发自动折叠
        let mut body = make_responses_turns(20);
        let original_uuid = "11111111-1111-4111-8111-111111111111";
        body["client_metadata"] = json!({
            "session_id": original_uuid,
            "thread_id": original_uuid,
            "x-codex-window-id": format!("{original_uuid}:0"),
            "x-codex-turn-metadata": json!({
                "session_id": original_uuid,
                "thread_id": original_uuid,
                "window_id": format!("{original_uuid}:0"),
                "window_number": 0
            })
            .to_string()
        });
        let original_len = body["input"].as_array().unwrap().len();
        let resp = client
            .post(format!("{proxy_url}/v1/responses"))
            .header("session-id", original_uuid)
            .header("thread-id", original_uuid)
            .header("x-client-request-id", original_uuid)
            .header("x-codex-window-id", format!("{original_uuid}:0"))
            .header(
                "x-codex-turn-metadata",
                json!({"session_id": original_uuid, "thread_id": original_uuid, "window_id": format!("{original_uuid}:0")})
                    .to_string(),
            )
            .json(&body)
            .send()
            .await
            .unwrap();
        let status = resp.status();
        let resp_text = resp.text().await.unwrap();
        assert_eq!(status, reqwest::StatusCode::OK, "body: {resp_text}");

        let first = captured.lock().unwrap().last().cloned().unwrap();
        // 折叠后会话标识必须整体轮换为新别名，星驰按这些标识判断“历史回退/前缀滑窗篡改”
        let alias = first.body["client_metadata"]["session_id"]
            .as_str()
            .expect("折叠后 client_metadata.session_id 应存在")
            .to_string();
        assert_eq!(alias.len(), 36, "别名应为 UUID 形状：{alias}");
        assert_ne!(alias, original_uuid);
        assert_eq!(
            first.body["client_metadata"]["thread_id"],
            json!(alias)
        );
        assert_eq!(
            first.body["client_metadata"]["x-codex-window-id"],
            json!(format!("{alias}:0"))
        );
        for name in ["session-id", "thread-id", "x-client-request-id"] {
            assert_eq!(
                first.headers.get(name).and_then(|v| v.to_str().ok()),
                Some(alias.as_str()),
                "出站请求头 {name} 应轮换为别名"
            );
        }
        assert_eq!(
            first
                .headers
                .get("x-codex-window-id")
                .and_then(|v| v.to_str().ok()),
            Some(format!("{alias}:0").as_str())
        );
        let sent_meta: Value = serde_json::from_str(
            first
                .headers
                .get("x-codex-turn-metadata")
                .and_then(|v| v.to_str().ok())
                .expect("x-codex-turn-metadata 应透传"),
        )
        .unwrap();
        assert_eq!(sent_meta["session_id"], json!(alias));
        assert_eq!(sent_meta["window_id"], json!(format!("{alias}:0")));
        let body_meta: Value = serde_json::from_str(
            first.body["client_metadata"]["x-codex-turn-metadata"]
                .as_str()
                .unwrap(),
        )
        .unwrap();
        assert_eq!(body_meta["session_id"], json!(alias));
        let sent_input = first.body["input"].as_array().unwrap();
        assert!(
            sent_input.len() < original_len,
            "折叠后 input 应更短：before={original_len}, after={}",
            sent_input.len()
        );
        assert!(
            sent_input[2]["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("<turn-guard-checkpoint"),
            "折叠摘要应插在系统提示之后：{}",
            sent_input[2]
        );
        assert_ne!(first.body["prompt_cache_key"], json!("sess-123"));
        let compacted_len = sent_input.len();

        // 2) 带 previous_response_id 的增量请求 → 由本地快照还原成完整上下文
        let mut follow_up = json!({
            "model": "gpt-test",
            "stream": false,
            "previous_response_id": "resp_e2e_1",
            "input": [{"type": "function_call_output", "call_id": "call_extra", "output": "done"}]
        });
        // 清空捕获，方便看第二次请求
        captured.lock().unwrap().clear();
        let resp = client
            .post(format!("{proxy_url}/v1/responses"))
            .json(&follow_up)
            .send()
            .await
            .unwrap();
        let status = resp.status();
        let resp_text = resp.text().await.unwrap();
        assert_eq!(status, reqwest::StatusCode::OK, "body: {resp_text}");

        let second = captured.lock().unwrap().last().cloned().unwrap();
        assert!(
            second.body.get("previous_response_id").is_none(),
            "上一轮的 previous_response_id 应被快照还原后移除"
        );
        let hydrated = second.body["input"].as_array().unwrap();
        // 折叠后的 input + 响应 output（1 条 assistant 消息）+ 本次增量（1 条）
        assert_eq!(
            hydrated.len(),
            compacted_len + 2,
            "还原后的 input 应为 折叠后 input + 上一轮 output + 本次增量"
        );

        // 3) 流式请求：response.completed 事件里的 response 也应存入快照（id 同样是 resp_e2e_1）
        let mut stream_body = make_responses_turns(3);
        stream_body["stream"] = json!(true);
        stream_body["previous_response_id"] = json!("resp_e2e_1");
        let resp = client
            .post(format!("{proxy_url}/v1/responses"))
            .json(&stream_body)
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), reqwest::StatusCode::OK);
        let sse_text = resp.text().await.unwrap();
        assert!(
            sse_text.contains("response.completed"),
            "流式响应应透传 response.completed：{sse_text}"
        );

        std::env::remove_var("XINGCHI_COMPACTOR_HOME");
        drop(proxy);
    }
}
