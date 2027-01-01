# CC Switch – eigene Anpassung (feat/codex-turn-compactor)

Persönlicher Fork auf Basis von [farion1231/cc-switch](https://github.com/farion1231/cc-switch) v4.0.66, der in den lokalen Proxy (127.0.0.1:15721) eine automatische Komprimierung von Codex-Unterhaltungen einbaut. Originalfunktionen, Dokumentation und Downloads stehen im Upstream-Repository bereit.

## Was dieser Branch ändert

- **Automatische Codex-Komprimierung (Standard: 85 Runden)**: Läuft Codex über das lokale Routing von CC Switch, wird alle N Anfragen der ältere Gesprächsverlauf zu einer Zusammenfassung verdichtet (standardmäßig ab 85 Runden, die letzten 25 Runden bleiben erhalten). Zusätzlich gibt es den Modus „leichter Übergang in eine neue Sitzung“ sowie das Wiederherstellen per `previous_response_id`. Die Konfiguration wird in `~/.xingchi-compactor/config.json` gelesen und geschrieben; Änderungen wirken sofort ohne Neustart.
- **Automatische Komprimierung eingebetteter Bilder**: Eingebettete Bilder über ca. 950 KB werden über macOS `sips` stufenweise unter den Schwellenwert gebracht.
- **Rotation der Sitzungskennung für Xingchi**: Beim Verdichten des Verlaufspräfixes werden auch die Sitzungskennungen (Request-Header und `client_metadata`) rotiert, um die 400-Ablehnung des Upstreams wegen „Verlauf zurückgesetzt / Präfixfenster manipuliert“ zu vermeiden.
- **Neue Einstiegspunkte**: ein eigener Bereich „Automatische Komprimierung“ als erster Eintrag unten in der Seitenleiste des Hauptfensters (oberhalb von MCP) und ein neuer Tab „Komprimierung“ neben „Nutzung“ im Menüleisten-Panel. Beide zeigen drei Kennzahlen und bieten eine optionale Aktualisierung im 2-Sekunden-Takt.
- **In-App-Updates deaktiviert**: Der Hinweis „Neue Version gefunden“ bleibt erhalten, Ein-Klick-Update, automatischer Download und Installationshinweise entfallen.

## Vorschau

Seite „Automatische Komprimierung“ oben in der Seitenleiste des Hauptfensters:

![compactor page](docs/images/fork/compactor-page.png)

Tab „Komprimierung“ im Menüleisten-Panel:

<img src="docs/images/fork/tray-compactor-tab.png" alt="tray compactor tab" width="320">

## Build

```bash
cd src
CARGO_PROFILE_RELEASE_STRIP=none CARGO_BUILD_JOBS=3 pnpm tauri build --bundles app
```

Das Ergebnis liegt unter `src-tauri/target/release/bundle/macos/CC Switch.app` (die Fehlermeldung zum fehlenden privaten Schlüssel für die Updater-Signatur kann ignoriert werden).

## Original

CC Switch Originalprojekt: [farion1231/cc-switch](https://github.com/farion1231/cc-switch). Das Original-README findet sich im Upstream-Repository (`README.md` / `README_DE.md` usw.).
