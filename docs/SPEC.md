# ZeroTivi — spec issue du reverse engineering de TeeVee 1.7.3

Source analysée : `teevee_1.7.3_arm64.deb` (Software Amusements, © 2026 All Rights Reserved).
Méthode : extraction du .deb, lecture du README embarqué, `readelf`/`strings` sur le binaire
(aarch64, strippé, **statique** : FFmpeg 7.1 + Mbed TLS 3.6.2 ; seules libc/libm/pthread/libdl en dynamique).

> **Licence** : TeeVee est propriétaire. On ne reprend ni son code, ni son logo (SALogo), ni ses polices
> rastérisées, ni ses listes de chaînes telles quelles. On réimplémente le *comportement* observable.
> Nos propres listes de chaînes, notre logo, nos assets.

## 1. Packaging APPLaunch (à reproduire tel quel)

```
/usr/share/APPLaunch/applications/zerotivi.desktop   # [Desktop Entry] Name, Exec, Icon=share/images/zerotivi.png, Categories
/usr/share/APPLaunch/share/images/zerotivi.png       # 48x48
/usr/share/APPLaunch/bin/zerotivi                    # script sh de lancement
/usr/share/APPLaunch/apps/zerotivi/{zerotivi,data/*,README.md,LICENSES.txt}
```
control : `Section: APPLaunch`, `Architecture: arm64`, `Depends: libc6 (>= 2.29)`.
Script de lancement : rotation du log `/tmp/<app>.log` → `.log.1`, fixe `HOME`, exporte `<APP>_DATA`,
`cd $HOME`, `exec` du binaire avec stdout/stderr vers le log.
(Bug upstream à ne pas copier : `Sysplause=true` dans le .desktop, faute de frappe.)

## 2. Matériel / E-S

| Fonction | Détail |
|---|---|
| LCD | framebuffer `/dev/fbN`, auto-détecté par taille **320x170** (via `/sys/class/graphics`), override `LCD_FB`, option `ROTATE` |
| HDMI | scrute `/sys/class/drm` toutes les 2 s ; si le bureau RPi l'occupe → dialogue *For good / Just now / Not now* → `sudo -S systemctl stop display-manager` (mot de passe jamais stocké) ; plein écran vidéo sur HDMI, LCD garde image+contrôles ; sinon LCD miroir en HDMI (scaling entier) |
| Clavier | evdev `/dev/input/*` ; touches fléchées OU lettres `fxzc` (haut/bas/gauche/droite, configurable `arrows=` dans settings.ini) ; couche *sym* du clavier M5 mappée via `/usr/share/keymaps/tca8418_keypad_m5stack_keymap.map` |
| Souris | clic onglet, clic ligne (1er = sélection, 2e = lecture), molette, clic droit = retour, bords gauche/droit en lecture = chaîne ±1 |
| Audio | voir §4 |

## 3. Interface

Splash (logo fade in/out, n'importe quelle touche = skip) → titre → onglets :
**TV · Retro · Radio · Browse · Favs**.

Touches : flèches/FXZC naviguer · ENTER lire · TAB ou ←/→ en liste = onglet · ←/→ en lecture = chaîne préc./suiv. ·
↑/↓ en lecture = volume · `-`/`+` volume, `M` mute · `1-9` saut chaîne TV · SPACE favori · `S` stop ·
ESC retour/stop (2× = quitter, Ctrl+Q quitte) · `K` check chaînes · `H` aide · `A` ajouter · `I` importer M3U ·
`D` supprimer (entrées « Mine » seulement) · `G` guide TV Retro · `R` redémarrer le programme.

## 4. Audio (partie la plus fragile, bien la reproduire)

1. Sans HDMI : **PipeWire via `pw-cat`** (sous-process, PCM sur stdin), gain ×1.7 + limiteur doux (volume système conseillé 70-80 %).
2. HDMI branché : ALSA `"default"`. Détection 1×/s, bascule à chaud.
3. Fallbacks : l'autre route → ALSA speaker par nom (`/proc/asound/cards`) → silence, retentative toutes les 5 s.
4. **Chaque open/write a un timeout** : un périphérique bloqué ne doit jamais geler l'app.
5. `libasound.so.2` chargé par `dlopen` (pas de dépendance de version) → en Rust : `libloading`, ou parler à `pw-cat`/`aplay` seulement.
6. Log de la route : `~/.local/share/<app>/sound.log` + stderr.

## 5. Données et fichiers utilisateur

| Fichier | Rôle |
|---|---|
| `$DATA/channels.m3u`, `radio.m3u`, `retro.txt` | listes intégrées (read-only) |
| `~/.config/<app>/channels.m3u`, `radio.m3u`, `retro.txt` | ajouts utilisateur (M3U standard, `#EXTINF:-1 group-title="G",Nom`) |
| `~/.config/<app>/settings.ini` | `volume=%d`, `v4l2=%d`, `arrows=%s` |
| `~/.config/<app>/favourites.m3u` | favoris |
| `~/.config/<app>/offline.txt` | chaînes mortes (cachées) |
| `~/.cache/<app>/` | listes de programmes Retro (1 semaine) + durées réelles apprises |

Format `retro.txt` : `Nom | groupe | requête Internet Archive` (le client ajoute `AND mediatype:movies`).

## 6. Réseau / APIs

- **Flux TV/radio** : HLS (`.m3u8`), http(s), rtmp. HLS via libavformat (cache de session TLS).
- **Radio Browser** : hôtes `all|at1|de1|nl1.api.radio-browser.info` (round-robin/failover)
  - `GET /json/stations/search?name=<n>&nameExact=true&hidebroken=true&order=votes&reverse=true&limit=5` (re-résolution d'une station en échec, 1 seule tentative)
  - `GET /json/stations/search?<params>` (onglet Browse : top UK, genres, recherche)
  - `GET /json/url/<stationuuid>` (résolution + compteur de clic)
- **Internet Archive** :
  - `GET https://archive.org/advancedsearch.php?q=<q>&fl[]=identifier&fl[]=title&fl[]=year&fl[]=runtime&sort[]=downloads desc&rows=400&output=json`
  - `GET https://archive.org/metadata/<identifier>/files` → choisir la copie MPEG-4 320x240 (LCD) ou H.264 plus grande (HDMI)
- Override : env `ARCHIVE` (URL de base de l'Archive).
- Playlists HLS temporaires : `/tmp/<app>-<pid>-<ptr>.m3u8`.

## 7. Logique « TV Retro » (grille déterministe)

1. Par chaîne : requête Archive → 400 résultats triés par téléchargements.
2. Ordre fixe : tri puis mélange **seedé par le nom de la chaîne**.
3. Lecture bout à bout depuis l'époque **2026-01-05** ⇒ `(now - epoch) mod somme(durées)` donne le programme et l'offset en cours : tous les appareils voient la même chose à la même minute.
4. Durées : `runtime` de l'API, corrigées par la durée réelle apprise en lecture (cache).
5. Programme sans copie lisible → sauté ; fin de programme → suivant automatique.
6. Guide (`G`) : grille chaînes × horloge, ligne « now », ←/→ jusqu'à +24 h, ENTER regarde ; sur HDMI 2 h de grille + détails + fenêtre vidéo en cours.
7. `R` : relance le programme depuis 0, puis la chaîne reprend le fil normal.

## 8. Vérification des chaînes TV

Au démarrage de l'app (1×/jour, ou si la liste a changé, ou touche `K`) : sonde de chaque flux en tâche de fond ;
les morts/bloqués géo → `offline.txt` et masqués. Si rien ne répond (pas de Wi-Fi) la liste reste inchangée.

## 9. Variables d'environnement (à garder pour la compat de test)

`DATA`, `LCD_FB`, `ROTATE`, `NO_HDMI`, `ALSA`, `DEBUG`, `NOCHECK`, `NOSPLASH`, `NONOTICE`,
`SCRIPT` (rejoue une séquence de touches : `"down enter wait:4000 shot:playing quit"`), `SHOT_DIR` (captures PPM 320x170), `BOOTSHOT`.
Le mode `SCRIPT`+`SHOT_DIR` est très utile pour des tests de non-régression : à garder.

## 10. Décodage vidéo

Décodage **logiciel**, 4 threads ; deblocking filter ignoré au-delà de 400 lignes ; V4L2 hw optionnel (`v4l2=1`, désactivé par défaut car peut bloquer indéfiniment). Sortie RGB565 vers le fb.

## 11. Architecture Rust proposée

Le point dur est le démux/décodage (HLS + H.264/MPEG-4 + AAC/MP3). Deux options :

- **A (recommandé)** : crate `ffmpeg-next` / `ffmpeg-sys-next` avec FFmpeg compilé statique minimal
  (`--disable-everything` + hls, mpegts, mov, http, tls, h264, mpeg4, aac, mp3, swscale, swresample). Même stratégie que l'original, cross-compile `aarch64-unknown-linux-gnu`.
- B : 100 % Rust (symphonia pour l'audio, openh264 pour la vidéo, démux HLS maison) — beaucoup plus long, perf CM0 incertaine.

Workspace (format de la famille zerostack : `crates/<nom>-core`, `-ui`, `-app`, voir la fiche de plateforme du 9 déc.) :
```
ZeroTivi/
  Cargo.toml, .cargo/config.toml, rustfmt.toml, deny.toml, app-builder.json, CHANGELOG.md, CLAUDE.md, LICENSE, README.md
  crates/
    zerotivi-core/    # M3U, planning Retro, Archive, iptv-org, réglages (pur, testé)           [écrit]
    zerotivi-proto/   # protocole et client du service d'écran externe                           [écrit]
    zerotivi-ext/     # service zerotivi-ext (SPI, GPIO, 5 V)                                    [écrit]
    zerotivi-ui/      # canvas, police, style, widgets, écrans, 4 langues, --demo --png         [à faire]
    zerotivi-app/     # fb, input, gh0st.rs, boucle principale, réseau (curl), média (FFmpeg)    [à faire]
  packaging/          # build-deb.sh, check-version.sh, icon.png
  assets/, screenshot/, dist/, docs/
```
Réseau : `curl` en processus externe avec limites de taille et de durée (convention de la famille, voir `zeromount`), pas de client HTTP maison.
Crates utiles : `evdev`, `memmap2`, `serde_json`, `libloading`. (Pas de `ureq` : `curl` externe.)

## 12. Ordre de travail suggéré

1. `core` : parseur M3U + schedule Retro déterministe + tests unitaires (aucun matériel requis).
2. `hal` + `ui` : écran/clavier/onglets, testables sur PC via un backend SDL/minifb.
3. `net` : Radio Browser, puis Archive.
4. `media` : radio d'abord (audio seul, `pw-cat`), puis vidéo.
5. HDMI, vérif des chaînes, guide.
6. Packaging .deb APPLaunch + test sur CardputerZero réel.

## Non déterminé (à vérifier sur appareil)

- Algorithme exact du mélange seedé (le hash du nom n'est pas identifiable sans désassemblage profond). On n'a pas besoin de l'identique si on ne vise pas la synchro avec TeeVee ; sinon désassembler avec REA.
- Layout pixel exact des écrans et palette : captures via `SCRIPT`/`SHOT_DIR` sur l'appareil.

## 13. Source supplémentaire : iptv-org/iptv

Dépôt `iptv-org/iptv` (licence **Unlicense**, mis à jour en continu). Il ne contient que des liens vers des flux publics,
pas de vidéo. Les playlists sont servies par GitHub Pages et sont en M3U standard, donc le parseur §5 les lit tel quel.

| URL (`https://iptv-org.github.io/iptv/…`) | Taille | Usage |
|---|---|---|
| `countries/<cc>.m3u` (ex. `fr.m3u`) | ~60 Ko | **défaut** : pays choisi par l'utilisateur |
| `categories/<cat>.m3u` (ex. `news.m3u`) | ~250 Ko | filtre par genre |
| `languages/<lang>.m3u` | variable | filtre par langue |
| `index.m3u`, `index.category.m3u`, `index.country.m3u` | 2,6–3 Mo | tout le catalogue, à éviter sur CM0 |
| `https://iptv-org.github.io/api/{streams,channels,feeds}.json` | 4–8 Mo | métadonnées (qualité, géo-blocage, logos), optionnel |

Format d'une entrée :
`#EXTINF:-1 tvg-id="6ter.fr@SD" tvg-logo="https://…" group-title="Entertainment",6ter (720p)` puis l'URL.
Les attributs `tvg-id`, `tvg-logo`, `group-title` sont à parser. En-tête : `x-tvg-url` (EPG XMLTV, ignorable en v1).

### Intégration dans ZeroTivi

1. **Nouvel onglet `IPTV`** (ou sous-menu de TV) : choix pays → catégorie, comme l'onglet Browse de Radio Browser.
2. **Téléchargement à la demande**, jamais embarqué dans le .deb (liste mouvante, 2,6 Mo). Cache dans
   `~/.cache/zerotivi/iptv/<cc>.m3u`, revalidation `If-None-Match`/`ETag`, TTL 24 h, hors-ligne = cache périmé.
3. **Parsing en flux** (ligne par ligne, pas de `serde` sur 8 Mo) : la RAM du CM0 est limitée.
4. **Tri/filtre** : retirer les flux `[Geo-blocked]` / `[Not 24/7]` si on le veut, et préférer la meilleure qualité quand un même `tvg-id` apparaît plusieurs fois (le suffixe `(720p)` est dans le nom).
5. **Résolution** : sur écran 320x170, ne pas tenter les flux > 720p ; mapper la hauteur vers la variante HLS la plus basse suffisante.
6. **Sonde de santé (§8)** : indispensable ici, une grande part des liens est morte. Sonder à la volée la chaîne sélectionnée plus les voisines visibles, pas toute la liste ; résultat dans `offline.txt` avec date, réessai après 7 jours.
7. **Favoris et « Mine »** fonctionnent pareil : on copie l'entrée dans `favourites.m3u`.
8. **Logos** (`tvg-logo`) : facultatif, à ignorer en v1 (images distantes, formats variés, écran minuscule).
9. **Mentions** : afficher « Playlists : iptv-org (Unlicense) » dans l'aide et `LICENSES.txt`, plus l'avertissement légal du README upstream (flux tiers, aucune garantie, licence TV du pays de l'utilisateur).

### Impact sur le workspace

- `core` : `m3u::parse_stream()` avec attributs ; `catalog` (pays/catégories/langues, liste fixe embarquée de codes ISO).
- `net` : `iptv::fetch(country|category|language)` avec cache disque + ETag.
- `ui` : écran de sélection pays/catégorie, liste paginée (milliers de lignes, virtualisée).

## 14. Écran externe (kit ScreenExpansionKit) : service `zerotivi-ext`

> **Correction du 18 déc. 2026 (lecture du journal de l'appareil et du contrat Gh0st OS).** La sandbox refuse `systemctl --user`
> (« Failed to connect to user scope bus ») et garde les unités utilisateur en lecture seule : démarrer le service par systemd
> ne marche pas avec l'Isolation. Le contrat dit aussi que le SPI et le GPIO restent accessibles selon les groupes de l'utilisateur,
> ce que cette section niait (« la sandbox ne peut pas ouvrir spidev/GPIO »). **L'app pilote donc le panneau directement**
> (`ext::DirectConnect`, mêmes `Session` et `Real` que le service) ; le service et la socket restent, choisis par
> `ZEROTIVI_EXT_MODE=service`, pour une app hors sandbox. La suite de cette section décrit le service ; lire le « pourquoi un service » avec cette réserve.

Matériel et init : voir `~/Documents/githubsuko/zerostack/ScreenExpansionKit/NOTES.md` (SEK, MIT, v0.1.1). On **ne dépend pas de SEK** et on ne le modifie pas.

### Matériel (rappel)
- Panneau **320x240**, ILI9488-compatible, SPI mode 0, 50 MHz, RGB565 (`COLMOD 0x55`), **pas de MISO**.
- Header EXT : SCK G11, MOSI G10, CS G7 (`/dev/spidev0.1`), DC G22, RST G26 (libgpiod, `/dev/gpiochip0`), 5 V = `/sys/class/leds/ext_5v_out/brightness` (éteint par défaut, groupe `gpio`).
- Init : reset matériel, `SWRESET`, `C0 17 15`, `C1 41`, `C5 00 12 80`, `B1 A0`, `B4 02`, `B6 02 22 3B`, `B7 C6`, `F7 A9 51 2C 82`, `COLMOD 0x55`, `MADCTL 0x88`, `INVON`, `SLPOUT` (+120 ms), `DISPON` (+300 ms), effacer 2 fois. Fenêtre `CASET 0..319`, `PASET 0..239`, `RAMWR`, blocs de 4096 octets. Ne pas utiliser le bit MV.
- `spi0` est partagé avec l'écran interne (CS0) : plafond de **10 à 20 maj/s** sous vidéo. Viser des flux ≤ 25 ips.
- Reprendre l'init de `panel.rs` de SEK en gardant la mention MIT d'origine.

### Pourquoi un service
Sandbox Gh0st OS : pas de root, pas d'accès garanti à spidev/GPIO pour une app (règle 8 du contrat Gh0st). Schéma officiel :
petit service système qui ne fait que ce travail, parlant par socket. Le motif à copier est dans `reference/packaging.md` du skill gh0st-app.

### Composants
- **`zerotivi-ext`** (service, hors sandbox, nom de fichier préfixé par le nom du paquet pour la politique de la Store) : possède SPI, GPIO, 5 V. Écoute `$XDG_RUNTIME_DIR/zerotivi-ext.sock` (à confirmer sur appareil : sinon `/run/zerotivi/ext.sock` avec droits de groupe).
  Cycle de vie : démarré par socket activation ou par `systemctl --user start` ; s'arrête et **libère tout** (panneau en veille, DC/RST en entrée, 5 V coupé) à la fermeture du dernier client, après 5 s d'inactivité, ou sur SIGTERM (< 3 s).
- **ZeroTivi** (app sandboxée) : backend de sortie `Ext` = client de la socket.

### Protocole socket (v1)
Trames binaires, little endian. Chaque message : `u8 type, u32 len, payload`.
| type | sens | contenu |
|---|---|---|
| `HELLO` | app→svc | version, nom de l'app |
| `PROBE` | app→svc | affiche une mire sur le panneau (6 bandes de couleurs, test décisif des notes SEK) |
| `FRAME` | app→svc | `u16 y0, u16 rows`, puis `rows*320*2` octets RGB565 (little endian, le service inverse en big endian) |
| `BLANK` | app→svc | noir + `DISPLAY OFF` |
| `BYE` | app→svc | libérer le matériel |
| `OK` / `ERR(code, texte)` | svc→app | acquittement |
Le service ne renvoie jamais d'état « écran présent » : il ne peut pas le savoir.

### Détection d'un écran branché : impossible, donc 5 règles
Écriture SPI réussie ≠ écran présent. Donc :
1. **Défaut = interne.** L'externe n'est utilisé que si l'utilisateur l'a choisi (`output=external` dans `settings.ini`).
2. **L'interne ne s'éteint jamais** en mode externe : il garde les contrôles/état. Pas de piège d'écran noir. `E` revient toujours à l'interne.
3. **Confirmation à la première activation** (ou si la config matérielle a changé) : le service affiche la mire sur l'externe, l'interne demande
   « Voyez-vous l'image sur l'écran externe ? O/N ». Sans réponse en 10 s ou sur N : retour à l'interne, `BYE`, 5 V coupé. Sur O : mémorisé (`ext_confirmed=1`).
4. **Échecs détectables → repli interne + message** : spidev/gpiochip inaccessibles, `ext_5v_out` absent, `ERR` du service, service qui ne répond pas en 3 s,
   ou **conflit** (voir ci-dessous).
5. **Câble débranché pendant l'usage : non détectable.** L'image s'arrête sur l'externe, l'interne continue. Limite connue et assumée.

### Conflit avec SEK
Les deux services veulent les mêmes ressources (spidev0.1, G22, G26, 5 V). Si `screenexpansion.service` est actif au démarrage de `zerotivi-ext` :
ne rien toucher, répondre `ERR(busy, "ScreenExpansionKit est actif")`, et proposer à l'utilisateur de l'arrêter (`systemctl --user stop screenexpansion.service`, uniquement sur sa demande).
Prendre un verrou exclusif sur `/dev/spidev0.1` (flock sur un fichier de verrou) pour que deux instances à nous ne coexistent jamais.

### Rendu
- Le cadre 320x240 est composé par ZeroTivi : vidéo en 4:3 plein cadre pour les copies Retro 320x240, 16:9 en 320x180 centré, noir autour.
- L'écran interne affiche titre, volume, guide, état de la connexion. Il ne se redessine que sur événement (libère du temps de bus pour l'externe).
- Envoi en **bande de lignes modifiées** (comme SEK) ; mesurer avec un mode `--bench` du service.

### Packaging
- Un seul .deb `zerotivi` : app + `zerotivi-ext` + unité systemd (le service est en **système** si la Store n'accepte que ceux-là, voir la politique `install_path_policy.py` du dépôt CardputerZero/packages : tout nom dans un dossier partagé doit commencer par le nom du paquet).
- `postinst` minimal (règle 10 du contrat Gh0st) : créer le groupe/udev si besoin, pas de téléchargement.
- Permission `X-Gh0st-Permissions` : `network` (flux).

### À vérifier sur appareil
1. Qui peut ouvrir `/dev/spidev0.1`, `/dev/gpiochip0` et `ext_5v_out` : groupe `gpio` suffit-il pour un service système lancé en utilisateur dédié ?
2. Chemin de socket accessible depuis la sandbox.
3. Fluidité réelle sous vidéo, avec `--bench`.
4. Possibilité d'éteindre le rétroéclairage interne (non fait par SEK) en mode « externe seul ».
5. Pas d'autre module sur EXT en même temps.

### Ordre de travail (mise à jour de §12)
`zerotivi-ext` est indépendant du média : le développer tôt (étape 2), tester sur appareil avec une mire (`PROBE`) puis un défilé de trames, avant de brancher la vidéo.
