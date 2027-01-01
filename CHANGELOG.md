# Ændringslog

Alle vigtige ændringer i RustFence står her. Formatet følger
[Keep a Changelog](https://keepachangelog.com/da/1.1.0/), og versionen følger
kalenderversionering (`YYYY.MÅNED.PATCH`).

## [2027.1.5] - 2027-01-01

### Rettet

- Indstillingsvinduet kan nu ændres i størrelse. De højre grupper, ikonlisten, feltet
  «Add icon» og knapperne «Add», «Reset appearance» og «Close» følger med, når vinduet gøres
  bredere. Vinduet kan ikke gøres mindre end den oprindelige størrelse, så felterne ikke
  klippes af til højre.

## [2027.1.4] - 2027-01-01

### Rettet

- Musemarkøren kunne vise en loading-cirkel (Windows' travle markør), når den var over en
  ramme eller et frit ikon. Rammens vinduesklasse bruger nu standardmarkøren, og rammen og
  ikonerne sætter selv den rigtige markør (hånd, flyt eller pil), så de ikke arver Explorers
  travle markør.

## [2027.1.3] - 2027-01-01

### Rettet

- Programmet kunne ikke starte i 2027.1.2, fordi registreringen af skrivebordsnotifikationer
  sendte både Desktop og Public Desktop i samme kald til Windows. Hver mappe registreres nu for
  sig, så appen starter normalt igen.

## [2027.1.2] - 2027-01-01

### Tilføjet

- **Skærmændringer live**: RustFence lytter til ændringer i skærme, opløsning og arbejdsområde,
  skalerer rammerne efter skærmens DPI og flytter rammer tilbage, hvis titellinjen ender uden
  for skærmen.
- **Eksport, import og backup**: indstillingerne kan eksportere og importere layoutet som JSON.
  Ved hver gemning gemmes en kopi af den gamle config i `backups`-mappen (højst én i timen,
  højst fem).
- **Hurtigere opdatering af skrivebordet**: skrivebordsnotifikationer fra Windows udløser en
  scanning med det samme; 15-sekunders scanningen er kun en sikkerhedsnet.
- **Egne organiseringsregler**: knappen «Rules…» åbner en dialog, hvor du laver regler ud fra
  rammenavn, filtyper, dele af navn eller sti og fil/undermappe. Regler vinder over de faste
  kategorier, og ved auto-organisering opretter de selv rammen, hvis den mangler.
- **Flervalg**: Ctrl+klik og Shift+klik vælger flere ikoner; træk eller «Move to» flytter hele
  udvalget.
- **Søgning i rammer**: skriv i en ramme for at finde ikoner. Match får en blå ring, Enter
  hopper til næste match, Backspace sletter og Esc rydder.
- **Tilpasselig genvej og solo-visning**: skift show/hide-genvejen i indstillingerne (standard
  `Ctrl+Alt+Space`), og vælg «Show only this fence» i en rammes menu.
- **Om RustFence og automatisk opdateringstjek**: versionsoplysninger og knappen «Check for
  updates on GitHub» i indstillingerne. Ved opstart henter appen den seneste udgivelse fra
  GitHub i baggrunden og viser «New version … is available on GitHub.», når der er en nyere
  udgave; ellers «You have the newest version.». Fejler netværket, står der blot, at det ikke
  kunne tjekkes.

## [2027.1.1] - 2027-01-01

### Tilføjet

- «Performance» i indstillingsvinduet: «Use the GPU» tegner rammernes baggrund og skygge med
  Direct3D 11 og falder tilbage til CPU, hvis GPU'en ikke kan bruges. «CPU» begrænser hele
  programmet til én logisk processor eller alle. GPU er slået fra, og CPU står på «All CPUs»
  som standard (`use_gpu: false`, `cpu_affinity: null`). Er Direct3D 11 ikke tilgængelig, vises
  GPU-valget som utilgængeligt og forbliver slået fra.

### Ændret

- README er nu en kort forside; alle tekniske detaljer står i `TECHNICAL.md`.

## [2027.1.0] - 2027-01-01

### Rettet

- Musen hænger eller hakker ikke længere under opstart. Dobbeltklik-hooket kører nu i sin egen
  tråd, så tegning ikke kan forsinke musen. Ikoner, der bliver klar i baggrunden, samles til én
  genmaling pr. 100 ms, og kun de berørte rammer og frie ikoner tegnes om. Første maling sker
  fra beskedløkken.

### Tilføjet

- Automatisk release-workflow (`.github/workflows/release.yml`): når en versionstag pushes,
  køres fmt, clippy og tests, binærer, installer og zip bygges, og filerne lægges på
  GitHub-releasen.

## [2026.12.7] - 2026-12-31

### Tilføjet

- Ikoner indlæses i baggrunden, så en stor ramme vises med det samme og får ikonerne få øjeblikke
  efter. Færdige ikoner gemmes og genbruges mellem kørsler i `%APPDATA%\RustFence\icon-cache`.
- Jævn rulning: baggrunden (skygge, glas og glans) genbruges fra cachen, så rulning kun tegner
  titel, celler og rullepind på ny.
- Kort animation, når en ramme klappes sammen eller udfoldes, og når rammerne skjules eller vises
  med quick-hide.
- Flere udseende-valg: farve på titeltekst og kant, styrke på skygge og glans samt temaerne
  Default, Soft og Bold.
- CLI og MCP: `fence lock-all`, `fence unlock-all`, `look get` og `look set` samt værktøjerne
  `lock_fences`, `get_look` og `set_look`.

### Ændret

- En låst ramme vises tydeligere med et låse-mærke i en lille baggrund i titlen.
- Rullepind og størrelsesgreb tegnes oven på det gemte indholdslag.

## [2026.12.6] - 2026-12-30

### Ændret

- Højreklik på en ramme viser nu «Lock fence» eller «Unlock fence» alt efter rammens tilstand.
  Punkterne «Lock all fences» og «Unlock all fences» er tilføjet til højreklik på en ramme, på
  skrivebordet og på tray-ikonet. Alle steder bruger samme funktion, så alle rammer låses eller
  oplåses på én gang.

## [2026.12.5] - 2026-12-30

### Rettet

- Musen hakker ikke længere, når den bevæger sig over en ramme med mange ikoner. Tegningen er nu
  delt i lag efter samme idé som PecoFence: baggrunden (skygge, farve og glans) tegnes direkte i
  pixelbufferen, indholdet (titel, ikoner, etiketter, rullepind) gemmes uden markeringer, og når
  musen eller markeringen flytter sig, tegnes kun de berørte felter om ovenpå den gemte baggrund.
  En ramme på 1400×1000 med 150 ikoner bruger nu 2–11 ms pr. musebevægelse i stedet for
  250–400 ms.

### Ændret

- Rullepind og størrelsesgreb tegnes nu i egne hjælpefunktioner, så de kan tegnes igen oven på de
  felter, der tegnes om.

## [2026.12.4] - 2026-12-30

### Tilføjet

- **Udseende-indstillinger** i indstillingsvinduet (gruppen «Appearance»): panel-gennemsigtighed
  (100 % ned til 30 %), hjørner (firkantede til runde), ikonstørrelse (32–64 px), titel- og
  etiketstørrelse, om titlen skal være centreret, om der skal være skygge og glas-glans, og om
  ikonetiketter skal vises. «Reset appearance» sætter alt tilbage til standard.
- **Egen gennemsigtighed pr. ramme** («Fence opacity»): følg standarden, eller vælg en anden
  værdi for den valgte ramme.
- **Lock all** og **Unlock all** i indstillingsvinduet. Afkrydsningsfeltet for én ramme hedder nu
  «Locked (no move or resize)».
- `rustfence-cli fence update --opacity N|default` og `opacity` i MCP-værktøjet `update_fence`.

### Ændret

- Gennemsigtighedslisten har flere trin: 100, 90, 80, 70, 60, 50, 40 og 30 %.

## [2026.12.3] - 2026-12-30

### Rettet

- Quick-hide (`Ctrl+Alt+Space` eller dobbeltklik på det tomme skrivebord) viser ikke længere
  Explorer-ikonerne. Når «Hide the Windows desktop icons» er slået til, forbliver
  Explorer-ikonerne skjult, så skrivebordet er enten rammer eller tomt.
- Dobbeltklik-hooket styres nu kun af indstillingen for dobbeltklik.

## [2026.12.2] - 2026-12-30

### Tilføjet

- **Indstillingsvindue**: klik på bakkeikonet, vælg «Settings…» i en menu, eller kør
  `rustfence --settings`. Her kan du oprette og slette rammer, skifte navn, farve og
  gennemsigtighed, låse og klappe rammer sammen, flytte ikoner til skrivebordet eller ind i
  den valgte ramme, køre auto-organisering og vælge, om Explorer-ikonerne skal skjules.
  Vinduet virker med både mus og tastatur (Tab, piletaster, Enter og Esc), og farveboksen
  viser også en egen hex-farve, hvis rammen har en. Vinduet åbnes automatisk ved første
  kørsel.
- **Vogterproces**: hvis RustFence bliver dræbt hårdt, viser en lille hjælpeproces
  Explorer-ikonerne igen.
- Nyt flag: `--settings`.

### Ændret

- **Nyt skrivebordslag**: rammer, frie ikoner og træk-skyggen er nu børnevinduer af
  Explorers skrivebordsvisning (`SHELLDLL_DefView`) i stedet for separate vinduer oven på
  skrivebordet. Det fjerner kampen om lagdelingen med andre vinduer. Kun Explorer-ikonlisten
  skjules.
- `Ctrl+Alt+Space` og dobbeltklik på det tomme skrivebord viser eller skjuler rammerne
  (quick-hide). «Bring to front» er fjernet, da børnevinduer altid ligger på skrivebordet.
- `rustfence-cli view` tager kun `hide` og `show`.

## [2026.12.1] - 2026-12-30

### Tilføjet

- **Installationsprogram**: `rustfence-2026.12.1-windows-x64-setup.exe` installerer RustFence
  for den aktuelle bruger uden administratorrettigheder. Det lægger filerne i
  `%LOCALAPPDATA%\Programs\RustFence`, opretter genveje i Start-menuen, føjer
  installationsmappen til brugerens `PATH` og opretter en post under «Apps og funktioner» med
  afinstallation. En kørende RustFence fra samme mappe lukkes pænt først. Kan køres uden
  dialoger med `/S` og med `--dir <sti>` og `--launch`. Installationsprogrammet er skrevet i
  ren Rust og ligger i `src/bin/rustfence-setup/`.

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
