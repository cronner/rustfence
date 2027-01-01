# RustFence — teknisk dokumentation

Denne fil samler de tekniske detaljer. Den korte introduktion står i [README.md](README.md).

## Installation og afinstallation

Installationsprogrammet (`rustfence-<version>-windows-x64-setup.exe`):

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
for at starte det bagefter, og `--dir <sti>` for en anden mappe. Find flere flag med
`rustfence-<version>-windows-x64-setup.exe --help`. Den portable zip og `.exe` virker stadig
uden installation.

## Indstillinger og config

Klik på bakkeikonet (eller højreklik og vælg «Settings…»), eller kør `rustfence --settings`,
for at åbne indstillingsvinduet. Her ændrer du rammer, ikoner og skrivebordsmuligheder med
mus og tastatur. Ændringer gemmes med det samme.

Grupperne i vinduet:

- **Fences** og **Icons in the selected fence**: navn, farve, gennemsigtighed, lås, sammenklapning
  samt hvilke ikoner der hører til rammen.
- **Appearance**: fælles udseende — panel-gennemsigtighed, hjørner, ikonstørrelse (32–64 px),
  titel- og etiketstørrelse, centreret eller venstrejusteret titel, skygge og glas-glans med
  styrke, farve på titel og kant, ikonetiketter til eller fra samt temaerne Default, Soft og Bold.
- **Desktop**: skjul Explorer-ikonerne, dobbeltklik for at skjule/vise, auto-organisér, egne
  regler («Rules…»), skift hotkey, eksportér/importér layout og åbn indstillingsmappen.
- **Performance**: «Use the GPU» og «CPU». Se «Performance: GPU og CPU» nedenfor.
- **About RustFence**: viser versionen, den automatiske opdateringsstatus og knappen «Check for
  updates on GitHub», som starter et nyt tjek og åbner
  `https://github.com/cronner/rustfence/releases/latest`.

Ved opstart henter `src/update.rs` den seneste udgivelse fra
`https://api.github.com/repos/cronner/rustfence/releases/latest` i en baggrundstråd med WinHTTP
(korte timeouts: 3–5 sekunder pr. trin). Er `tag_name` nyere end programmets version, viser indstillingsvinduet
«New version … is available on GitHub.»; ellers vises «You have the newest version.». Kan den
ikke komme på nettet, står der «Could not check for updates.», og resten af appen er uændret.
Resultatet gemmes ikke i config og giver ingen dialoger.

Config ligger i `%APPDATA%\RustFence\config.json`. Brug `--config <sti>` for en anden fil.
Filen er JSON. Filer fra ældre versioner kan mangle felter; de får en standardværdi, når de
læses.

Øverste niveau (standard i parentes):

- `version` (`1`): config-formatets version.
- `fences` (`[]`): listen af rammer. Hver ramme har `id`, `title`, `x`, `y`, `width`, `height`,
  `collapsed` (`false`), `color` (`slate`), `opacity` (`null` = følg den fælles indstilling),
  `locked` (`false`), `auto_category` (`null`) og `items` (liste af fulde stier).
- `hide_desktop_icons` (`true`) og `double_click_peek` (`true`): de to skrivebordsvalg.
- `use_gpu` (`false`) og `cpu_affinity` (`null`): performance-valgene; se «Performance: GPU og CPU».
- `opacity` (`null`) og `look`: fælles gennemsigtighed og udseende.
- `desktop_icons` (`[]`), `free_positions` (`{}`), `disabled_categories` (`[]`), `next_id`
  (`1`), `hotkey` (`"Ctrl+Alt+Space"`) og `rules` (`[]`): frie ikoner, deres celleplaceringer,
  fjernede auto-kategorier, næste ramme-id, den globale show/hide-genvej og egne
  organiseringsregler.

Hver regel i `rules` har `id`, `fence` (rammens titel), `extensions` (liste uden punktum),
`name_contains`, `path_contains` og `kind` (`"any"`, `"files"` eller `"folders"`, standard
`any`). En regel matcher, når alle udfyldte betingelser passer. Regler vinder over de faste
kategorier under auto-organisering og når nye ikoner dukker op. Ved auto-organisering oprettes
en manglende ramme med `auto_category: "rule:<id>"`; et nyt ikon, der matcher en regel, går
straks til reglens ramme, hvis den findes. Sletter brugeren den regel-ejede ramme, slettes
reglen også.
Genvejen (`hotkey`) skrives fx `Ctrl+Alt+Space` eller `Ctrl+Shift+F9` og registreres på ny,
når du trykker «Apply». Kan Windows ikke registrere den, står den slået fra, og menuerne virker
stadig.

Ved hver gemning kopieres den gamle `config.json` til `backups/config-<unix-tid>.json`, højst
én gang i timen og højst fem filer. Eksport/import i indstillingerne bruger JSON i samme
format; import normaliserer filen og flytter rammer ind på de nuværende skærme.

Felter i `look` (standard i parentes): `corner_radius` (`12`; 0–28), `shadow` (`true`), `sheen`
(`true`), `icon_size` (`48`; 24–96), `title_scale` (`100`; 70–160), `label_scale` (`100`;
70–160), `center_title` (`true`), `show_labels` (`true`), `title_color` (`""` = automatisk),
`border_color` (`""` = automatisk), `shadow_strength` (`52`; 0–100) og `sheen_strength` (`100`;
0–100).

Tallene i `look` er logiske pixels eller procent og skaleres med skærmens DPI. Rammernes `x`,
`y`, `width` og `height` er fysiske pixels. `opacity` og `color` på formen `#AARRGGBB` kan være
gennemsigtige; `opacity` er 0–255.

Flag til `rustfence.exe` (se `rustfence --help`):

- `--config <sti>`: brug en anden config-fil.
- `--settings`: åbn indstillingsvinduet (også på en kørende RustFence).
- `--no-hide-icons`: lad Explorer-ikonerne være synlige.
- `--area x,y,w,h`: læg nye rammer inden for dette område.
- `--quit` og `--restore-icons`: afslut programmet, eller vis Explorer-ikonerne igen.
- `--scan-dir <mappe>`: læs ikoner fra denne mappe i stedet for skrivebordet (kan gentages). Ved
  en normal start kan mappen ændre rammerne og gemmes i config; brug `--no-hide-icons` under test.
- `--preview <mappe>`, `--probe-icon <sti> [px]` og `--info`: diagnostik uden at ændre config
  eller skrivebordet.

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

## Performance: GPU og CPU

GPU er slået fra (`use_gpu: false`), og CPU står på «All CPUs» (`cpu_affinity: null`) som
standard.

- **GPU** (`use_gpu`): baggrunden (skygge, glas-gradient og glans) tegnes af en Direct3D
  11-compute-shader i `src/gpu.rs` og kopieres tilbage til vinduets bitmap. Titel, etiketter,
  ikoner og rullepind tegnes fortsat på CPU med GDI+. Hvis Direct3D 11 ikke kan bruges, tegnes
  baggrunden på CPU. Så vises GPU-valget som utilgængeligt i indstillingerne og forbliver slået
  fra. GPU-stien er ikke aktiveret uden brugerens valg.
- **CPU** (`cpu_affinity`): begrænser hele programmets tråde til én logisk processor med
  `SetProcessAffinityMask`. Valget anvendes straks i indstillingerne og ved næste opstart.
  «All CPUs» gendanner masken med alle processorer. En ugyldig værdi i config falder tilbage
  til alle CPU'er.

Ikoner indlæses i baggrunden og gemmes i en lokal ikon-cache, så store rammer vises med det
samme. Rulning genbruger baggrunden fra cachen og tegner kun titel, celler og rullepind på ny.
Klap sammen, udfold og quick-hide har en kort animation.

## Skærmændringer, søgning og udvalg

RustFence lytter til `WM_DISPLAYCHANGE` og `WM_SETTINGCHANGE` (arbejdsområde) og sammenligner
desuden skærmenes arbejdsområder med jævne mellemrum. Ved en ændring skaleres hver rammes
geometri efter dens skærms DPI-forhold, og `layout::rescue_position` flytter rammer, hvis
titellinje ikke længere er synlig, ind på nærmeste skærm.

Skrivebordsændringer kommer fra `SHChangeNotifyRegister` (se `src/notify.rs`), så en ny eller
slettet fil opdages med det samme. En 15-sekunders scanning er kun en sikkerhedsnet.

Et klik på en ramme giver den tastaturfokus. Mens fokus er der, filtrerer indtastede tegn
ikonerne: match får en blå ring, og en lille bjælke viser antallet. Backspace sletter et tegn,
Enter hopper til næste match, og Esc rydder søgningen.

Ctrl+klik føjer ikoner til udvalget, Shift+klik vælger et interval, og et træk i et valgt ikon
flytter hele udvalget. Højreklik på et valgt ikon lader «Move to» flytte alle valgte ikoner.

## Teknisk opbygning

- Ren Rust (edition 2024) på Windows 10/11, 64-bit. Ingen WebView2 og ingen C/C++-afhængigheder.
- Win32 og GDI+ via `windows`-crate'et (0.101). GPU-stien bruger Direct3D 11 og shader-kompilatoren
  i Windows (`d3dcompiler_47.dll`); intet ekstra runtime-krav.
- Rammerne ligger som børnevinduer af Explorers skrivebordsvisning i stedet for som løse vinduer
  oven på skrivebordet, så de ikke kæmper med andre vinduer om lagdelingen.
- RustFence skjuler Explorer-ikonerne, mens det kører, og viser dem igen, når det lukker — også
  hvis det crasher eller bliver dræbt. En markør i config-mappen bruges til at reparere
  skrivebordet efter en hård nedlukning.
- Ikon-cachen ligger i standardopsætningen i `%APPDATA%\RustFence\icon-cache`; bruger du
  `--config <sti>`, ligger den i en `icon-cache`-mappe ved siden af den valgte config-fil. Config
  skrives via en midlertidig fil og omdøbes, så en afbrudt skrivning ikke ødelægger den.
- Vigtige kildefiler: `src/main.rs` (opstart og flag), `src/app.rs` (vinduer og hændelser),
  `src/paint.rs` (tegning), `src/gpu.rs` (GPU-baggrund), `src/icons.rs` (ikoner og cache),
  `src/model.rs` (config og data), `src/rules.rs` (regler for auto-organisering),
  `src/hotkey.rs` (genvejsparsing), `src/notify.rs` (skrivebordsnotifikationer),
  `src/file_dialog.rs` (åbn/gem-dialoger), `src/update.rs` (opdateringstjek),
  `src/settings_ui.rs` (indstillinger), `src/rules_ui.rs` (regel-dialog), `src/commands.rs`
  (CLI/MCP-kommandoer).

## Byg fra kilde

Kræver Rust (edition 2024) på Windows:

    cargo build --release --bins
    cargo test --release

Kontrol før release:

    cargo fmt --check
    cargo clippy --all-targets -- -D warnings
    cargo test

Installationsprogrammet lægger de to exe-filer ind i sig selv, så byg dem først:

    cargo build --release --bins
    cargo build --release --features installer --bin rustfence-setup

## Versionering og release

RustFence bruger kalenderversioner som Home Assistant: `YYYY.MÅNED.PATCH`, fx `2026.12.0`.
Måneden har ikke foranstillet nul. `Cargo.toml` er den eneste kilde; `build.rs` kontrollerer
manifest og versionstal i `assets/rustfence.rc` og `assets/rustfence.manifest`.

Workflowet `.github/workflows/release.yml` kører, når en versionstag (`v*`) pushes. Det kører
fmt, clippy og tests, bygger binærer, installer og zip og lægger filerne på GitHub-releasen.

## Licens

RustFence er udgivet under [GPL-3.0-or-later](LICENSE) (GNU General Public License v3 eller
senere).
