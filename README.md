# RustFence

RustFence samler ikonerne på dit Windows-skrivebord i pæne glass-rammer («fences»).
Du kan flytte, farvelægge, låse, klappe sammen og sortere rammerne, mens RustFence
holder Explorer-ikonerne væk. Programmet er lille og hurtigt og skrevet i ren Rust.

## Download og installation

Krav: Windows 10 eller 11, 64-bit.

Hent den nyeste udgave under [Releases](https://github.com/cronner/rustfence/releases/latest).

- `rustfence-...-setup.exe` — installationsprogram til Windows.
- `rustfence-...-windows-x64.zip` — bærbar udgave med `rustfence.exe` og `rustfence-cli.exe`.
- `rustfence-...-windows-x64.exe` — selve programmet, som kan køres uden installation.

Filen er ikke kodesigneret. Windows kan derfor vise en advarsel første gang:
vælg «Flere oplysninger» → «Kør alligevel».

Installationsprogrammet installerer for den aktuelle bruger uden
administratorrettigheder og laver genveje i Start-menuen. Dine indstillinger ligger
i `%APPDATA%\RustFence` og røres ikke ved installation eller afinstallation.

## Funktioner

- Grupper skrivebordets ikoner i glass-rammer med titel og valgfri farve.
- Træk og skalér rammer; de snapper til kanter og til hinanden.
- Træk ikoner mellem rammer eller tilbage til skrivebordet.
- Lås, klap sammen eller ekspandér rammer.
- Sortér efter navn, dato, type eller størrelse.
- Tilpas udseende: gennemsigtighed, hjørner, ikon- og tekststørrelse, skygge, glans,
  farver og temaer.
- Vis eller skjul alle rammer med `Ctrl+Alt+Space` (kan ændres i indstillingerne) eller et
  dobbeltklik på det tomme skrivebord. Vælg «Show only this fence» for at se én ramme ad gangen.
- Vælg flere ikoner med Ctrl+klik eller Shift+klik, og træk dem samlet til en anden ramme.
- Skriv i en ramme for at finde et ikon; Enter hopper til næste match, og Esc rydder søgningen.
- Lav dine egne regler for auto-organisering, fx «filer med .pdf i navnet Rapport skal i rammen
  Dokumenter». Ved auto-organisering opretter reglerne selv rammen, hvis den mangler.
- Rammerne følger skærm-, opløsnings- og skaleringændringer live; en ramme, der ender uden for
  skærmen, flyttes tilbage.
- Eksportér og importér layoutet som JSON, og få en automatisk backup i `backups`-mappen.
- Under «Performance» kan du vælge GPU-tegning og en bestemt CPU. GPU er slået fra, og CPU
  står på «All CPUs» som standard. Under «About RustFence» står versionen. RustFence tjekker
  automatisk for nye udgaver ved opstart og viser det der; knappen starter et nyt tjek og åbner
  GitHub-releases.

## Kom i gang

1. Installer og start RustFence.
2. Klik på bakkeikonet for at åbne indstillingsvinduet.
3. Træk rammerne på plads, og tilpas dem, som du vil have dem.

RustFence skjuler Explorer-ikonerne, mens det kører, og viser dem igen, når det lukker.
Det sker også, hvis programmet skulle crashe eller blive dræbt.

## Teknisk dokumentation

Den tekniske dokumentation ligger i
[TECHNICAL.md](https://github.com/cronner/rustfence/blob/main/TECHNICAL.md) på GitHub. Her står
om at bygge selv, kommandolinjen og AI/MCP, config-filen, GPU og CPU, installation uden
dialoger og den tekniske opbygning.

## Licens

RustFence er udgivet under [GPL-3.0-or-later](LICENSE).
