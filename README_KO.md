# CC Switch 커스텀 버전 (feat/codex-turn-compactor)

[farion1231/cc-switch](https://github.com/farion1231/cc-switch) v4.0.66 기반의 개인 포크로, 로컬 프록시(127.0.0.1:15721)에 Codex 대화 자동 압축을 내장했습니다. 원본 기능·문서·다운로드는 상위 저장소를 참고하세요.

## 이 브랜치의 변경 사항

- **Codex 자동 압축(기본 85턴)**: Codex가 CC Switch 로컬 라우팅을 거칠 때 N턴마다 오래된 대화를 요약으로 접어 넣습니다(기본 85턴에서 실행, 최근 25턴 유지). '경량 새 세션 인계' 모드와 `previous_response_id` 스냅샷 복원도 지원합니다. 설정은 `~/.xingchi-compactor/config.json`을 읽고 쓰며 저장 즉시 적용됩니다(재시작 불필요).
- **인라인 이미지 자동 압축**: 요청에 포함된 약 950KB 초과 인라인 이미지를 macOS `sips`로 단계적으로 임계값 이하로 압축합니다.
- **Xingchi 세션 ID 순환**: 히스토리 앞부분을 접을 때 세션 ID(요청 헤더와 `client_metadata`)도 함께 바꿔, 상위 서버의 '히스토리 되돌림 / 프리픽스 슬라이딩 윈도 변조' 400 차단을 피합니다.
- **새로운 진입 화면**: 메인 창 왼쪽 사이드바 하단 첫 항목(MCP 위)에 독립된 '자동 압축' 페이지를 추가했고, 메뉴 막대 패널에는 '사용량' 옆에 '압축' 탭을 추가했습니다. 두 곳 모두 통계 숫자 세 개를 표시하며 2초마다 실시간 새로고침을 켤 수 있습니다.
- **인앱 업데이트 차단**: '새 버전 감지' 알림은 남기되 원클릭 업데이트·자동 다운로드·설치 안내는 표시하지 않습니다.

## 화면 미리보기

메인 창 왼쪽 사이드바 첫 항목의 '자동 압축' 페이지：

![compactor page](docs/images/fork/compactor-page.png)

메뉴 막대 패널의 '압축' 탭：

<img src="docs/images/fork/tray-compactor-tab.png" alt="tray compactor tab" width="320">

## 빌드

```bash
cd src
CARGO_PROFILE_RELEASE_STRIP=none CARGO_BUILD_JOBS=3 pnpm tauri build --bundles app
```

산출물은 `src-tauri/target/release/bundle/macos/CC Switch.app`입니다(updater 서명 개인 키 누락 오류는 무시해도 됩니다).

## 원본

CC Switch 원본 프로젝트: [farion1231/cc-switch](https://github.com/farion1231/cc-switch). 원본 README는 상위 저장소의 `README.md` / `README_KO.md` 등을 참고하세요.
