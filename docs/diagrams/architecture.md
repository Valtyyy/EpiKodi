# Code architecture

<sub>/code-diagram · 2026-12-08 · feat/epic-05-2-repositories @ 922c183 + uncommitted #37 work</sub>

## Crates

```mermaid
flowchart LR
    subgraph rust["Cargo workspace"]
        tauri["src-tauri"]
        infra["infra"]
        repo["om-repo (SQLite)"]
        mpv["player-mpv (empty)"]
        api["remote-api (empty)"]
        core["core (om-core)"]
        proto["ext-protocol (empty)"]
        host["ext-host (empty binary)"]
    end
    subgraph front["pnpm workspace"]
        tv["ui/tv"]
        remote["ui/remote"]
        shared["ui/shared"]
    end
    tauri --> infra --> core
    tauri --> repo --> core
    tauri --> mpv --> core
    tauri --> api --> core
    tauri --> core
    core --> proto
    host --> proto
    tv --> shared
    remote --> shared
    core -. "ts-rs types" .-> shared
    tauri -. "serves build" .-> tv
    linkStyle 4,5,6,7,9,10 stroke-dasharray:4
```

Dashed: declared but unused (cargo `unused_dependencies` warning). No arrow breaks the expected direction.

## Services and ports

```mermaid
flowchart LR
    Settings[SettingsService] --> SRepo{{SettingsRepository}}
    Settings --> Env{{Environment}}
    Settings --> Secrets{{SecretStore}}
    Settings -- "view()" --> View["SettingsView (read-only)"]
    Input[InputService] --> Bridge{{UiBridge}}
    Ping[PingService] --> Clock{{Clock}}
    Ping --> Bus["EventBus (no subscriber)"]
    Boot["bootstrap: Repositories"] --> SRepo
    Boot --> Src{{"SourceRepository (no service yet)"}}
    Boot --> Media{{"MediaRepository (no service yet)"}}
    Boot --> Prog{{"ProgressRepository (no service yet)"}}
    Boot --> Dev{{"DeviceRepository (no service yet)"}}
    Boot --> Ext{{"ExtensionRepository (no service yet)"}}
```

Every repository is built once at startup over the same SQLite pool and stamps rows with `Clock`.

| Port | Real | Fake |
|---|---|---|
| `SettingsRepository` | `SqliteSettingsRepository` (om-repo) | `MemorySettingsRepository` |
| `SourceRepository` | `SqliteSourceRepository` (om-repo) | `MemoryRepositories` |
| `MediaRepository` | `SqliteMediaRepository` (om-repo) | `MemoryRepositories` |
| `ProgressRepository` | `SqliteProgressRepository` (om-repo) | `MemoryRepositories` |
| `DeviceRepository` | `SqliteDeviceRepository` (om-repo) | `MemoryRepositories` |
| `ExtensionRepository` | `SqliteExtensionRepository` (om-repo) | `MemoryRepositories` |
| `Environment` | `ProcessEnvironment` (infra) | `MemoryEnvironment` |
| `SecretStore` | `KeyringSecretStore` (infra) | `MemorySecretStore` |
| `Clock` | `SystemClock` (infra) | `ManualClock` |
| `UiBridge` | `TauriUiBridge` (src-tauri, event `ui-event`) | `RecordingUiBridge` |

The six repositories run the same `repository_contract_tests!` suite on the fakes and on SQLite `:memory:`.

## Boundary

```mermaid
flowchart LR
    subgraph client["ui/tv TauriApiClient"]
        si["sendInput()"]
        gs["getSettings()"]
        us["updateSettings()"]
        ss["setSecret()"]
        cs["clearSecret()"]
        oe["onUiEvent()"]
    end
    subgraph cmds["Tauri commands"]
        c0["send_input"]
        c1["get_settings"]
        c2["update_settings"]
        c3["set_secret"]
        c4["clear_secret"]
        c5["ping (no UI caller)"]
    end
    phone["ui/remote HttpApiClient.sendInput()"] -. "POST /api/v1/input (no route yet)" .-> routes["remote-api: no routes"]
    si --> c0 --> i["InputService.send()"] --> b{{UiBridge}} -- "UiEvent::Input" --> oe
    gs --> c1 --> s1["SettingsService.snapshot()"]
    us --> c2 --> s2["SettingsService.update()"]
    ss --> c3 --> s3["SettingsService.set_secret()"]
    cs --> c4 --> s4["SettingsService.clear_secret()"]
    c5 --> p["PingService.ping()"]
```

## Frontend

```mermaid
flowchart TB
    subgraph shared["ui/shared"]
        apiS["api: ApiClient, TvApiClient, providers, TanStack Query, fake"]
        errors["errors: toAppError, formatError, errorField"]
        focus["focus: useRovingGrid, spatial nav, focusRing"]
        input["input: createInputHandler"]
        theme["theme: parseTheme, applyTheme, theme.css"]
        gen["generated: 18 ts-rs types"]
    end
    subgraph tv["ui/tv"]
        main["main.tsx"]
        app["App: Root picks the screen"]
        hooks["api/settings.ts: useSettings, useUpdateSettings"]
        tauriApi["api/tauri.ts"]
        tvin["TvInput"]
        comps["components: Announcer, Button, Card, Dialog, FieldError, List"]
        wizard["FirstRunWizard"]
        settings["SettingsScreen, Field, SecretField"]
        kb["KeyboardDialog, VirtualKeyboard"]
    end
    subgraph remote["ui/remote"]
        rapp["App: placeholder page"]
        http["api/http.ts: HttpApiClient (unused by App)"]
    end
    main --> theme
    main --> app
    app --> tauriApi --> apiS
    app --> hooks --> apiS
    app --> tvin --> input
    tvin --> focus
    app --> wizard --> settings
    app --> settings --> kb
    settings --> comps
    wizard --> comps
    comps --> focus
    settings --> errors
    http --> apiS
    apiS --> gen
```

## Gaps vs ARCHITECTURE.md

- Missing services (§3): Source, Scan, Library, Metadata, Playback, Extension, Pairing, RemoteServer. Their repositories exist but nothing consumes them yet.
- Undocumented service: `PingService` (wiring example) and its `ping` command.
- Missing ports (§3): `SourceProvider` (open PR #142), `MetadataProvider`, `ArtworkStore`, `PlayerEngine`, `ExtensionRuntime`.
- Undocumented port: `Environment`.
- Control API (§8): no route, no WebSocket, no stream gateway; `HttpApiClient` already targets `POST /api/v1/input`.
