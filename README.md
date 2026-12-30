# RustFence

En hurtig og let organizer til skrivebordsikoner på Windows, skrevet i ren Rust.
RustFence samler ikonerne i glass-rammer («fences»), som du kan flytte, farvelægge,
låse, klappe sammen og sortere. Den bruger kun Win32 og GDI+ — ingen WebView2 og
ingen C/C++-afhængigheder.

## Download

Hent den nyeste udgave under [Releases](https://github.com/cronner/rustfence/releases/latest).
Filerne hedder `rustfence-<version>-windows-x64.zip` og `rustfence-<version>-windows-x64.exe`,
fx `rustfence-2026.12.0-windows-x64.zip`.

- Zip-filen indeholder `rustfence.exe`, `rustfence-cli.exe`, `README.md` og `LICENSE`.
- `.exe`-filen er selve programmet.

Krav: Windows 10 eller 11, 64-bit. Programmet skal ikke installeres; læg filerne i en mappe
og start `rustfence.exe`.

## Funktioner

- Grupper skrivebordets ikoner i glass-rammer med titel og farve (slate, blue, violet,
  emerald, amber, rose, cyan, light, teal glass eller din egen `#RRGGBB` / `#AARRGGBB`).
- Træk ikoner mellem rammer eller tilbage til skrivebordet.
- Træk og skaler rammer med snapping til kanter og til hinanden.
- Lås, klap sammen eller ekspander en ramme.
- Sorter efter navn, dato, type eller størrelse.
- `Ctrl+Alt+Space` viser rammerne foran.
- RustFence skjuler Explorer-ikonerne, mens det kører, og viser dem igen, når det lukker
  (også hvis det crasher).
- Ikon i meddelelsesområdet (bakken).

## Kommandolinje og AI

`rustfence-cli.exe` styrer den kørende app og svarer med JSON:

    rustfence-cli status
    rustfence-cli fence list
    rustfence-cli fence create --title "Arbejde" --color blue
    rustfence-cli item move "Rapport.docx" --to Arbejde
    rustfence-cli organize

Se alle kommandoer med `rustfence-cli --help`.

`rustfence-cli mcp` starter en MCP-server over stdin/stdout (JSON-RPC 2.0) med 12 værktøjer,
så AI-assistenter kan læse og ændre skrivebordet. Registrér den fx med:

    claude mcp add rustfence -- rustfence-cli mcp

## Indstillinger

Config ligger i `%APPDATA%\RustFence\config.json`. Brug `--config <sti>` for en anden fil.

    rustfence --help

viser alle flag, herunder `--no-hide-icons`, `--area`, `--preview`, `--restore-icons` og `--quit`.

## Byg fra kilde

Kræver Rust (edition 2024) på Windows:

    cargo build --release --bins
    cargo test --release

## Versionering

RustFence bruger kalenderversioner som Home Assistant: `YYYY.MÅNED.PATCH`, fx `2026.12.0`.
Måneden har ikke foranstillet nul. `Cargo.toml` er den eneste kilde; `build.rs` kontrollerer
manifest og versionstal i `assets/rustfence.rc`.

## Licens

RustFence er udgivet under [GPL-3.0-or-later](LICENSE) (GNU General Public License v3 eller
senere).
