# RustFence

En hurtig og let organizer til skrivebordsikoner på Windows, skrevet i ren Rust.
RustFence samler ikonerne i glass-rammer («fences»), som du kan flytte, farvelægge,
låse, klappe sammen og sortere. Den bruger kun Win32 og GDI+ — ingen WebView2 og
ingen C/C++-afhængigheder.

## Download

Hent den nyeste udgave under [Releases](https://github.com/cronner/rustfence/releases/latest).
Filerne hedder:

- `rustfence-<version>-windows-x64-setup.exe` — installationsprogram til Windows.
- `rustfence-<version>-windows-x64.zip` — `rustfence.exe`, `rustfence-cli.exe`, `README.md` og `LICENSE`.
- `rustfence-<version>-windows-x64.exe` — selve programmet, som kan køres uden installation.

Krav: Windows 10 eller 11, 64-bit. Filen er ikke kodesigneret, så Windows kan vise en
advarsel første gang («Flere oplysninger» → «Kør alligevel»).

### Installer

Start `rustfence-...-setup.exe` og svar på spørgsmålene. Installationsprogrammet:

- installerer for den aktuelle bruger, så der kræves ingen administratorrettigheder;
- lægger filerne i `%LOCALAPPDATA%\Programs\RustFence`;
- laver genveje i Start-menuen og en post under «Apps og funktioner»;
- føjer installationsmappen til brugerens `PATH`, så `rustfence-cli` virker i en terminal;
- lukker en kørende RustFence fra samme mappe, før filerne udskiftes.

Indstillinger i `%APPDATA%\RustFence` røres ikke. Afinstaller via «Apps og funktioner»,
genvejen «Uninstall RustFence» eller `uninstall.exe` i installationsmappen.

Installationsprogrammet kan også køres uden dialoger:

    rustfence-<version>-windows-x64-setup.exe /S
    rustfence-<version>-windows-x64-setup.exe /S --dir D:\Apps\RustFence --launch
    "%LOCALAPPDATA%\Programs\RustFence\uninstall.exe" /S

`/S` (eller `--silent`) installerer uden spørgsmål og starter ikke programmet. Brug `--launch`
for at starte det bagefter, og `--dir <sti>` for en anden mappe. Se alle flag med
`rustfence-<version>-windows-x64-setup.exe --help`. Den portable zip og `.exe` virker stadig
uden installation.

## Funktioner

- Grupper skrivebordets ikoner i glass-rammer med titel og farve (slate, blue, violet,
  emerald, amber, rose, cyan, light, teal glass eller din egen `#RRGGBB` / `#AARRGGBB`).
- Udseende-indstillinger: panel-gennemsigtighed (fælles eller pr. ramme), hjørner,
  ikonstørrelse (32–64 px), titel- og etiketstørrelse, centreret eller venstrejusteret titel,
  skygge og glas-glans med styrke, farve på titel og kant, ikonetiketter til eller fra samt
  temaerne Default, Soft og Bold.
- Træk ikoner mellem rammer eller tilbage til skrivebordet.
- Træk og skaler rammer med snapping til kanter og til hinanden.
- Lås, klap sammen eller ekspander en ramme. Lås/oplås også alle rammer på én gang fra
  højreklik-mapperne og indstillingsvinduet.
- Ikoner indlæses i baggrunden og gemmes i en lokal ikon-cache, så store rammer vises med det
  samme. Rulning genbruger baggrunden fra cachen og tegner kun titel, celler og rullepind på
  ny. Klap sammen, udfold og quick-hide har en kort animation.
- Sorter efter navn, dato, type eller størrelse.
- Indstillingsvindue: klik på bakkeikonet eller vælg «Settings…» i en menu.
- `Ctrl+Alt+Space` (eller dobbeltklik på det tomme skrivebord) viser eller skjuler rammerne.
- RustFence skjuler Explorer-ikonerne, mens det kører, og viser dem igen, når det lukker
  (også hvis det crasher eller bliver dræbt).
- Rammerne ligger som børn af Explorers skrivebordsvisning i stedet for som løse vinduer oven
  på skrivebordet, så de ikke kæmper med andre vinduer om lagdelingen.
- Ikon i meddelelsesområdet (bakken).

## Kommandolinje og AI

`rustfence-cli.exe` styrer den kørende app og svarer med JSON:

    rustfence-cli status
    rustfence-cli fence list
    rustfence-cli fence create --title "Arbejde" --color blue
    rustfence-cli fence update Arbejde --opacity 80 --locked
    rustfence-cli fence lock-all
    rustfence-cli look get
    rustfence-cli look set --preset soft --title-color "#FFD166"
    rustfence-cli item move "Rapport.docx" --to Arbejde
    rustfence-cli organize

Se alle kommandoer med `rustfence-cli --help`.

`rustfence-cli mcp` starter en MCP-server over stdin/stdout (JSON-RPC 2.0) med 15 værktøjer,
så AI-assistenter kan læse og ændre skrivebordet. Registrér den fx med:

    claude mcp add rustfence -- rustfence-cli mcp

## Indstillinger

Klik på bakkeikonet (eller højreklik og vælg «Settings…»), eller kør `rustfence --settings`,
for at åbne indstillingsvinduet. Her ændrer du rammer, ikoner og skrivebordsmuligheder med
mus og tastatur. Gruppen «Appearance» styrer, hvordan alle rammer ser ud (gennemsigtighed,
hjørner, ikon- og tekststørrelse, skygge og glans med styrke, titel- og kantfarve, temaer og
etiketter). «Lock all» og «Unlock all» låser eller åbner alle rammer. Ændringer gemmes med det
samme.

Config ligger i `%APPDATA%\RustFence\config.json`. Brug `--config <sti>` for en anden fil.

    rustfence --help

viser alle flag, herunder `--settings`, `--no-hide-icons`, `--area`, `--preview`,
`--restore-icons` og `--quit`.

## Byg fra kilde

Kræver Rust (edition 2024) på Windows:

    cargo build --release --bins
    cargo test --release

Installationsprogrammet lægger de to exe-filer ind i sig selv, så byg dem først:

    cargo build --release --features installer --bin rustfence-setup

## Versionering

RustFence bruger kalenderversioner som Home Assistant: `YYYY.MÅNED.PATCH`, fx `2026.12.0`.
Måneden har ikke foranstillet nul. `Cargo.toml` er den eneste kilde; `build.rs` kontrollerer
manifest og versionstal i `assets/rustfence.rc`.

## Licens

RustFence er udgivet under [GPL-3.0-or-later](LICENSE) (GNU General Public License v3 eller
senere).
