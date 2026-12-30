# Ændringslog

Alle vigtige ændringer i RustFence står her. Formatet følger
[Keep a Changelog](https://keepachangelog.com/da/1.1.0/), og versionen følger
kalenderversionering (`YYYY.MÅNED.PATCH`).

## [2026.12.0] - 2026-12-30

Første udgave af RustFence.

### Tilføjet

- **Glass-rammer på skrivebordet**: RustFence samler skrivebordsikoner i rammer, som du kan
  flytte, skalere og farvelægge (slate, blue, violet, emerald, amber, rose, cyan, light,
  teal glass eller din egen `#RRGGBB` / `#AARRGGBB`).
- **Flyt ikoner**: træk et ikon til en anden ramme eller tilbage til skrivebordet.
- **Snapping**: rammer snapper til kanter og til hinanden, når du flytter eller skalerer dem.
- **Lås, klap sammen og ekspander** en ramme, og sorter efter navn, dato, type eller størrelse.
- **Ctrl+Alt+Space** viser alle rammer foran.
- **Skjuler Explorer-ikonerne**, mens RustFence kører, og viser dem igen, når det lukker
  eller crasher.
- **Bakkeikon** i meddelelsesområdet med menu.
- **rustfence-cli**: 14 kommandoer med JSON-output til at styre den kørende app.
- **MCP-server**: `rustfence-cli mcp` giver AI-assistenter 12 værktøjer til at læse og
  ændre skrivebordet.
- **Kalenderversionering**: `YYYY.MÅNED.PATCH`, fx `2026.12.0`.
