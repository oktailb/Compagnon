# Cahier des Charges — Compagnon IA Natif pour GNOME

> **Nom de code :** GNOME Companion

---

## 1. Vision et Principes Fondateurs

L'objectif est de transposer sur un bureau Linux/GNOME standard le concept d'un compagnon IA omniscient mais strictement collaboratif, capable d'assister l'utilisateur dans toute activité créative, bureautique ou ludique (rédaction, dessin, gestion de documents, jeux tour par tour) sans jamais se transformer en agent autonome incontrôlable.

Le système repose sur **quatre invariants non négociables** :

1. **Zéro autonomie non sollicitée (Human-in-the-loop strict) :** le compagnon n'agit jamais de son propre chef, ne lance pas de tâches en arrière-plan et ne modifie rien sans demande explicite.
2. **Zéro destruction par construction :** aucun outil de suppression de fichier, de vidage de corbeille, de commande shell destructive ou d'écrasement irréversible n'existe dans le registre d'outils.
3. **BYOK & Souveraineté (Local-first) :** l'utilisateur fournit ses propres clés API (cloud) ou connecte un modèle local (Ollama, `llama.cpp`, vLLM). Aucune donnée ne quitte la machine en dehors des requêtes explicitement envoyées au fournisseur choisi.
4. **Dégradation gracieuse :** le compagnon privilégie toujours les API structurées (MCP, plugins natifs, D-Bus, UNO) et ne recourt à la vision + simulation d'entrées qu'en dernier ressort.

---

## 2. Architecture Technique Globale

Pour éviter tout gel ou crash du compositeur `gnome-shell` (Mutter) et survivre aux mises à jour semestrielles de GNOME, la logique métier est totalement découplée de l'extension.

```text
+-------------------------------------------------------------------+
|                     GNOME Shell (Processus Mutter)                |
|  [ Extension GJS : UI Compagnon, HUD, Validation, Kill Switch ]   |
|  [ Pont Privilégié : Meta.Window, Shell.Screenshot, VirtualInput ]|
+---------------------------------+---------------------------------+
                                  | D-Bus (Session Bus, asynchrone)
+---------------------------------v---------------------------------+
|                  Daemon Local (Service systemd --user)            |
|  +-----------------------+  +----------------------------------+  |
|  |  Cœur IA & Contexte   |  |  Moteur de Permissions & Audit   |  |
|  |  - Routeur BYOK/LLM   |  |  - Validation par niveau         |  |
|  |  - Mémoire de session |  |  - Blacklist apps sensibles      |  |
|  |  - Client MCP         |  |  - Journal d'audit local         |  |
|  +-----------+-----------+  +----------------+-----------------+  |
|              |                               |                    |
|  +-----------v-------------------------------v-----------------+  |
|  |             Orchestrateur d'Outils (Cascade)                |  |
|  |  [1] Serveurs MCP   [2] D-Bus/UNO   [3] AT-SPI2  [4] libei  |  |
|  +-------------------------------------------------------------+  |
+-------------------------------------------------------------------+
                                  |
       +--------------+-----------+-----------+--------------+
       v              v                       v              v
  [GIMP 3 /       [LibreOffice            [TinySPARQL    [Apps Wayland
   Serveurs MCP]   (API UNO)]              & .desktop]    & XWayland]
```

---

## 3. Spécifications Fonctionnelles

### 3.1. Interface Utilisateur (Extension GNOME Shell)

- **Indicateur Top Bar :** icône discrète indiquant l'état du compagnon (*Inactif*, *Écoute/Réflexion*, *En attente de validation*, *Action en cours*).
- **Panneau latéral / HUD rétractable :** accessible via raccourci clavier global (ex. `Super + Space` ou `Super + A`), permettant de converser, voir le contexte capturé (fenêtre active, fichiers attachés) et suivre le plan d'action proposé.
- **Bandeau de validation (Human-in-the-loop) :** lorsqu'une action nécessite l'accord de l'utilisateur, un bandeau non-bloquant s'affiche avec le détail exact de l'action (ex. « Insérer 14 lignes dans LibreOffice Writer », « Créer un calque "Ombre" dans GIMP ») et trois choix : **Autoriser**, **Autoriser pour cette session/app**, **Refuser**.
- **Kill Switch instantané :** raccourci matériel global (ex. `Escape` maintenu ou `Super + Shift + Escape`) coupant immédiatement toute injection d'entrées et annulant l'appel d'outil en cours.
- **Gestion des exclusions :** liste noire d'applications (gestionnaires de mots de passe comme KeePassXC/Bitwarden, terminaux root, applications bancaires) où l'extension bloque automatiquement toute lecture de contexte ou capture d'écran.

### 3.2. Moteur IA, BYOK et Protocole MCP

- **Connecteurs LLM :** support natif des API compatibles OpenAI, Anthropic, Google Gemini et des moteurs locaux (Ollama, `llama.cpp`).
- **Stockage des secrets :** clés API stockées exclusivement dans le GNOME Keyring via `libsecret` (jamais en clair dans un fichier de config).
- **Support Client MCP (Model Context Protocol) :**
  - Découverte et chargement dynamique de serveurs MCP locaux (`stdio`) ou distants (`Streamable HTTP` / SSE legacy) déclarés dans `~/.config/gnome-companion/mcp.json`.
  - Exposition transparente des outils, ressources et prompts MCP au LLM, filtrés par le moteur de sécurité.
- **Gestion du contexte :** attachement manuel ou semi-automatique de la fenêtre active, du texte sélectionné, d'une capture ciblée ou de fichiers locaux.

### 3.3. Découverte de l'Environnement

- **Inventaire applicatif :** parsing des fichiers `.desktop` système, utilisateur et Flatpak (`/var/lib/flatpak/exports/share/applications`) pour savoir ce qui est installé et lançable.
- **Découverte de données locales :** requêtes D-Bus vers TinySPARQL (ex-Tracker) pour rechercher des documents par nom, contenu ou métadonnées, complétées par la lecture de `~/.local/share/recently-used.xbel`.
- **Introspection temps réel :** récupération via l'extension de la liste des fenêtres ouvertes, de leurs titres, classes WM (`app_id`), géométries et de l'espace de travail actif.

### 3.4. Stratégie de Pilotage en Cascade

Le daemon sélectionne automatiquement le niveau le plus fiable disponible pour l'application cible :

| Priorité | Mécanisme | Périmètre | Exemple concret |
| :---: | :--- | :--- | :--- |
| **1** | **MCP & Plugins natifs** | Apps extensibles ou déjà dotées d'un serveur MCP | Piloter GIMP 3 via un plugin Python-MCP (calques, tracés Bézier, pinceaux), piloter un IDE ou un navigateur. |
| **2** | **APIs Système / Métier** | Bureautique, fichiers, médias | Lancer LibreOffice avec `--accept=socket...` et écrire un poème formaté via UNO ; contrôler la musique via MPRIS ; créer un `.md` ou `.odt`. |
| **3** | **AT-SPI2 (Accessibilité)** | Apps GTK, Qt, Electron, Firefox | Lire l'arbre UI d'une fenêtre, localiser une zone de texte ou un bouton par son rôle sémantique, lire un plateau de jeu textuel/UI. |
| **4** | **Vision + `libei` / `VirtualInput`** | Fallback universel (jeux graphiques, apps propriétaires) | Capturer la fenêtre via `Shell.Screenshot`, analyser l'état visuel (ex. damier), puis simuler un clic/glisser ou une frappe clavier. |

### 3.5. Cas d'Usage de Référence (Tests d'Acceptation)

- **Rédaction bureautique :** l'utilisateur demande « Ouvre LibreOffice Writer et écris un sonnet sur Kobe ». Le compagnon lance Writer (ou se connecte à l'instance), demande validation, puis insère le texte formaté (titre + strophes).
- **Création assistée dans GIMP 3 :** l'utilisateur demande « Dessine un ciel nocturne minimaliste sur un nouveau calque ». Le plugin MCP GIMP crée le calque, applique un dégradé et trace des formes sans jamais écraser le calque de l'utilisateur.
- **Jeu tour par tour :** l'utilisateur joue aux dames (app locale ou web) et demande « C'est ton tour, joue les noirs » ou « Quel est le meilleur coup ? ». Le compagnon observe le plateau (AT-SPI2 ou capture ciblée), raisonne, annonce son coup et — après accord ou en mode « tour par tour validé » — effectue le déplacement.

---

## 4. Modèle de Sécurité et Matrice de Permissions

Le moteur de permissions intercepte chaque appel d'outil avant son exécution, indépendamment de ce que demande le LLM.

| Niveau | Catégorie d'action | Comportement par défaut | Exemple |
| :---: | :--- | :--- | :--- |
| **L0** | Lecture passive & découverte | Autorisé (sauf apps blacklistées) | Lister les apps `.desktop`, interroger TinySPARQL, lire le titre de la fenêtre active. |
| **L1** | Capture de contenu / Vision | Indicateur visuel + accord initial par session | Capture d'une fenêtre précise, lecture d'un fichier mentionné par l'utilisateur. |
| **L2** | Création & Interaction non-destructive | Validation explicite requise (Bandeau UI) | Lancer une app, écrire du texte dans un éditeur, créer un calque GIMP, cliquer sur une case de jeu. |
| **L3** | Modification de fichier existant | Validation explicite + sauvegarde automatique (`.bak` ou copie) | Éditer un document existant sur disque. |
| **L4** | Actions destructrices / Système | **Interdit par construction (Hard-coded)** | Suppression de fichier (`rm`, `unlink`, `trash`), exécution shell arbitraire, modification de paramètres système critiques. |

> **Journal d'audit :** chaque appel d'outil (horodatage, outil, paramètres, décision utilisateur) est consigné localement dans `~/.local/state/gnome-companion/audit.jsonl`.

---

## 5. Spécifications Non-Fonctionnelles

- **Stabilité du bureau :** aucun appel réseau, aucun parsing lourd et aucune attente synchrone dans l'extension GJS. Si le daemon crash, l'extension passe proprement en état « Déconnecté » sans perturber GNOME Shell.
- **Compatibilité :** GNOME Shell 46 à 49+ sous Wayland natif (support X11 secondaire/optionnel).
- **Performances :** empreinte RAM du daemon au repos `< 50 Mo` ; latence de l'interface HUD `< 50 ms` à l'ouverture.
- **Confidentialité :** option de masquage automatique des notifications système pendant une capture d'écran ; aucune persistance des captures d'écran sur disque (traitement en mémoire uniquement).

---

## 6. Stack Technique Recommandée

| Composant | Technologie | Justification |
| :--- | :--- | :--- |
| **Extension GNOME** | GJS (JavaScript ESM) + Clutter/St (+ option UI chat GTK4/Libadwaita) | Seul langage natif supporté par GNOME Shell. Doit rester `< 1 500` lignes ; le chat riche peut être déporté dans une app compagnon GTK4/Libadwaita. |
| **IPC Extension ↔ Daemon** | D-Bus (`org.gnome.Companion.*`) | Standard natif GNOME, typage fort, asynchrone, gestion propre des signaux. |
| **Daemon Principal** | Rust (`tokio`, `zbus`, `reqwest`, `rmcp`, `ashpd`) | Faible empreinte mémoire, binaire unique facile à packager, sécurité mémoire, excellent écosystème D-Bus (`zbus`), XDG Portals (`ashpd`) et async. |
| **Secrets** | `oo7` (Rust) / `libsecret` | Intégration native au GNOME Keyring et au portail Secret (compatible Flatpak). |
| **Accessibilité** | `atspi` (crate Rust sur D-Bus) | Accès direct à l'arbre AT-SPI2 sans couche Python lourde. |
| **Injection d'entrées** | `ashpd` (`RemoteDesktop` Portal) + `reis` (`libei`) ; fallback `Clutter.VirtualInputDevice` | Respecte l'architecture de sécurité Wayland moderne et la politique de revue d'extensions.gnome.org. |
| **Plugins Applicatifs** | Python 3 (GIMP 3 GObject Introspection, LibreOffice UNO) | Écosystème natif de scriptage de GIMP 3 et LibreOffice, exposés via socket Unix local / bridge MCP. |

---

## 7. Roadmap de Développement

La feuille de route est conçue de manière incrémentale : chaque phase produit un outil utilisable et testable en conditions réelles.

> **Stratégie de jalons :** viser une **V1 publiable dès la fin de la Phase 2** (socle complet, sécurisé, BYOK, MCP et bureautique), puis livrer les **Phases 3 et 4 en V2** (GIMP 3, Vision + `libei`, jeux tour par tour). Les durées ci-dessous correspondent à une estimation cible en temps plein ; prévoir plutôt **6 à 9 mois temps plein** (ou davantage à temps partiel) pour atteindre la Phase 5 avec le niveau de finition attendu.

### Phase 0 — Fondations & Preuves de Concept *(Semaines 1–2)*

**Objectif :** valider les points techniques critiques sous Wayland avant d'écrire l'UI.

**Livrables :**
- Spécification de l'interface D-Bus (introspection XML) entre l'extension et le daemon.
- Squelette d'extension GNOME (GNOME 47/48/49) exposant : fenêtre active, liste des fenêtres, capture ciblée (`Shell.Screenshot`) et test d'injection clavier/souris.
- Squelette du daemon Rust en service `systemd --user` communicant avec l'extension via `zbus`.

**Critère de validation :** une commande CLI envoyée au daemon capture la fenêtre active et tape « Hello World » dans un éditeur de texte Wayland.

---

### Phase 1 — MVP « Compagnon Conscient du Contexte » *(Semaines 3–6)*

**Objectif :** obtenir un compagnon BYOK utilisable au quotidien en lecture et conversation.

**Livrables :**
- UI du panneau latéral dans l'extension (chat, streaming des réponses, sélecteur de contexte) + fenêtre de préférences GTK4/Libadwaita (`prefs.js` ou petite app compagnon).
- Intégration BYOK (OpenAI, Anthropic, Gemini, Ollama) + stockage des clés dans GNOME Keyring.
- Modules de découverte : scanner `.desktop`, client TinySPARQL (recherche de fichiers), lecture de `recently-used.xbel`.
- Liste noire d'applications sensibles.

**Critère de validation :** on peut demander au compagnon « Résume le dernier PDF que j'ai ouvert » ou « Qu'est-ce que j'ai d'ouvert sur mon bureau ? » avec réponse en streaming dans le HUD.

---

### Phase 2 — Moteur de Sécurité, MCP & Bureautique *(Semaines 7–11)*

**Objectif :** permettre au compagnon d'agir proprement sur les applications et documents avec validation humaine.

**Livrables :**
- Moteur de permissions (niveaux L0 à L4), bandeau de validation natif dans GNOME Shell, Kill Switch global et journal `audit.jsonl`.
- Client MCP intégré au daemon (support `stdio` et `Streamable HTTP` / SSE legacy) permettant de brancher n'importe quel serveur MCP existant.
- Connecteur LibreOffice (UNO) exposé comme outil interne ou serveur MCP : lancer Writer/Impress, créer un document, insérer du texte structuré.
- Intégration AT-SPI2 : lire l'arbre d'accessibilité de la fenêtre active et cibler des widgets par rôle/nom.

**Critère de validation :** le cas d'usage « Ouvre LibreOffice Writer et écris un poème » fonctionne de bout en bout avec validation utilisateur et sans simulation de souris. *(Jalon V1 publiable.)*

---

### Phase 3 — Création Visuelle (GIMP 3) & Fallback Universel *(Semaines 12–16)*

**Objectif :** étendre les capacités aux outils créatifs graphiques et aux applications sans API.

**Livrables :**
- Plugin GIMP 3 (Python/GI) exposant un serveur MCP : gestion des calques, création de tracés/sélections, dessin au pinceau, filtres de base, export non-destructif.
- Pipeline Vision + `libei` (fallback niveau 4) : capture ciblée de la fenêtre, grille de coordonnées optionnelle pour améliorer la précision visuelle du LLM, exécution d'actions souris/clavier validées.
- Sauvegarde automatique avant toute modification de fichier (niveau L3).

**Critère de validation :** le compagnon dessine un élément sur un nouveau calque dans GIMP 3 via MCP, et sait cliquer sur un bouton d'une application tierce sans API via le fallback Vision + `libei`.

---

### Phase 4 — Jeux Tour par Tour, Workflows & Polish UX *(Semaines 17–20)*

**Objectif :** rendre l'expérience fluide sur des interactions multi-tours (jeux, co-création longue).

**Livrables :**
- Mode « Session Collaborative » : autorisation temporaire bornée à une seule fenêtre (ex. le plateau de dames) pour éviter de cliquer sur *Autoriser* à chaque coup, tout en gardant le Kill Switch actif et un indicateur visuel permanent.
- Gestion des workflows multi-étapes visibles dans le HUD (liste des étapes prévues avant lancement).
- Gestion fine des erreurs (ex. si une fenêtre perd le focus pendant une action, pause immédiate plutôt que de taper dans la mauvaise fenêtre).

**Critère de validation :** une partie complète de dames contre ou avec le compagnon se déroule sans faux clics ni perte de contrôle.

---

### Phase 5 — Packaging, Documentation & Distribution *(Semaines 21–22)*

**Objectif :** rendre le projet installable proprement et maintenable.

**Livrables :**
- Packaging du daemon (`PKGBUILD` pour Arch/AUR, paquet `.deb`/`.rpm`, unité `systemd --user`).
- Mise en conformité de l'extension avec les règles de revue d'extensions.gnome.org (EGO) (nettoyage strict dans `disable()`, zéro fuite de signaux).
- Documentation développeur pour ajouter de nouveaux serveurs MCP applicatifs (Blender, Inkscape, Krita…).

---

## 8. Analyse des Risques, Détails Techniques et Recommandations

Cette section recense les principaux points de friction techniques identifiés pour GNOME/Wayland, les **cas à risques** à anticiper et les **moyens de bien faire** pour sécuriser l'implémentation.

### Synthèse des risques

| Domaine | Criticité | Risque principal | Mitigation clé |
| :--- | :---: | :--- | :--- |
| **Wayland / EGO / Portals** | **Élevée** | Rejet sur `extensions.gnome.org` d'un pont D-Bus trop privilégié ; casse d'APIs internes Mutter entre versions de GNOME. | Passer par les XDG Desktop Portals (`ashpd` + `libei`) ; authentifier strictement le D-Bus privé de l'extension. |
| **UI dans GNOME Shell (`St`)** | **Moyenne** | Limites de `Clutter/St` pour un chat riche (Markdown, copie, pièces jointes) et dépassement des `< 1 500` lignes GJS. | Limiter l'extension au Top Bar, bandeau de validation et Kill Switch ; déporter le chat dans une app GTK4/Libadwaita. |
| **Sécurité MCP tiers & `libei`** | **Élevée** | Contournement indirect de l'invariant L4 (destruction via outil MCP externe ou clic/raccourci simulé ; *prompt injection*). | Classer les outils MCP tiers en L2/L3 par défaut, filtrer `destructiveHint`, bloquer les raccourcis critiques côté `libei`. |
| **Plugin GIMP 3 ↔ MCP** | **Moyenne** | Un plugin GIMP 3 est lancé par GIMP (pas en `stdio` autonome) ; dessin libre au pinceau peu fiable pour un LLM. | Exposer un socket Unix local depuis GIMP + bridge MCP ; privilégier calques, tracés Bézier, dégradés et filtres GEGL. |
| **LibreOffice UNO** | **Moyenne** | Impossible de se connecter à une instance déjà lancée sans `--accept=socket,...`. | Double stratégie : détection socket / instance dédiée + fallback édition `.odt` hors-ligne avec sauvegarde `.bak`. |
| **AT-SPI2** | **Moyenne** | Support inégal sur Electron/Chromium et arbres DOM géants lents. | Timeouts D-Bus stricts (`< 500 ms`), élagage par rôles sémantiques, fallback automatique vers Vision. |
| **Vision + `libei` (Jeux)** | **Élevée** | Erreurs de coordonnées (HiDPI / fractional scaling), décalages d'une case, perte de focus en cours d'action. | Normalisation HiDPI, grille étiquetée (*Set-of-Mark*), validation de focus avant chaque événement, moteur de règles/extraction structurée. |
| **Planning & Périmètre** | **Élevée** | 22 semaines très serrées en solo au vu de la diversité des couches techniques. | Phase 0 en *go/no-go* strict ; livraison incrémentale **V1 (fin Phase 2)** puis **V2 (Phases 3–4)**. |

---

### 8.1. Conformité `extensions.gnome.org` (EGO), Wayland & XDG Portals

- **Cas à risques :**
  - Les reviewers d'EGO refusent fréquemment les extensions exposant sur le Session Bus D-Bus des méthodes de capture d'écran (`Shell.Screenshot`) ou d'injection clavier/souris (`Clutter.VirtualInputDevice`), car **tout processus tiers de la session utilisateur** pourrait les invoquer abusivement.
  - Les APIs internes de `gnome-shell` / Mutter (`Meta.Window`, `Shell.Screenshot`, `Clutter.Seat`) ne sont pas stables d'une version majeure à l'autre (GNOME 46 → 49+).
  - L'ouverture d'une session XDG Portal `RemoteDesktop` affiche une boîte de dialogue système de consentement au démarrage.
- **Détails techniques & moyens de bien faire :**
  - Privilégier les **XDG Desktop Portals** côté daemon via `ashpd` (`org.freedesktop.portal.RemoteDesktop` pour obtenir un descripteur `libei`/`reis`, et `ScreenCast`/`Screenshot` pour la capture), afin de respecter le modèle de sécurité Wayland natif et limiter le code privilégié dans l'extension.
  - Exploiter le paramètre `persist_mode` (v2 du portail `RemoteDesktop`) pour mémoriser l'autorisation et éviter de réafficher la boîte système à chaque redémarrage.
  - Pour les capacités sans équivalent portal (liste des fenêtres, géométries, fenêtre active, bandeau de validation), restreindre strictement l'interface D-Bus de l'extension : vérifier l'identité de l'appelant (`GetConnectionUnixProcessID` / `GetConnectionUnixUser`) et exiger un **jeton de session éphémère** échangé via un fichier `0600` dans `$XDG_RUNTIME_DIR/gnome-companion/`.
  - Isoler tous les appels internes Mutter dans un module adaptateur dédié (`compat.js`) pour absorber les changements entre GNOME 46, 47, 48 et 49+.

---

### 8.2. Interface Utilisateur : Extension GJS (`Clutter/St`) vs App GTK4 / Libadwaita

- **Cas à risques :**
  - `St` (Shell Toolkit) n'est pas conçu pour un client de chat riche : absence de rendu Markdown natif, sélection/copie de texte partielle pénible dans `St.Label`, gestion rudimentaire des blocs de code, du défilement long et du glisser-déposer de fichiers.
  - Tout coder dans l'extension fait rapidement exploser la limite cible de `< 1 500` lignes et augmente le risque de fuites de signaux/mémoire dans le processus `gnome-shell`.
- **Détails techniques & moyens de bien faire :**
  - **Découpage recommandé :**
    - **Dans l'extension GJS :** indicateur Top Bar, raccourci global, bandeau de validation rapide (Human-in-the-loop), Kill Switch global, détection de la blacklist et introspection des fenêtres.
    - **Dans une app compagnon GTK4 / Libadwaita** (binaire Rust `gtk4-rs` + `libadwaita`, ou fenêtre dédiée) : panneau latéral de conversation, streaming Markdown, pièces jointes, historique de session, préférences et visualisation du journal d'audit.
  - L'extension pilote simplement l'affichage, le focus et le placement latéral de cette fenêtre compagnon via D-Bus.

---

### 8.3. Invariant « Zéro Destruction » (L4) face aux Serveurs MCP Tiers et à `libei`

- **Cas à risques :**
  - L'interdiction hard-codée (L4) garantit l'innocuité des **outils internes**, mais un serveur MCP externe ajouté par l'utilisateur dans `mcp.json` peut exposer des actions destructrices (`rm`, suppression en base, envoi d'e-mail, exécution shell).
  - La simulation clavier/souris (`libei`) peut indirectement déclencher des actions irréversibles (cliquer sur *Supprimer*, envoyer `Shift+Delete`, exécuter une commande dans un terminal).
  - **Prompt injection indirecte :** un document lu, une page web inspectée via AT-SPI2 ou une capture d'écran peut contenir des instructions malveillantes incitant le LLM à appeler un outil non sollicité.
- **Détails techniques & moyens de bien faire :**
  - **Politique par défaut stricte pour MCP :** tout outil issu d'un serveur MCP externe est classé au minimum en **L2** (ou **L3** si écriture) et ne peut jamais obtenir L0/L1 automatiquement.
  - Inspecter les annotations MCP (`readOnlyHint`, `destructiveHint`, `idempotentHint`) : bloquer par défaut tout outil déclaré `destructiveHint: true` (sauf opt-in explicite de l'utilisateur dans la config) et exiger une validation systématique sur les paramètres réels.
  - Dans la couche `libei`, maintenir une **liste de blocage d'actions critiques** (raccourcis système type `Ctrl+Alt+Del`, `Alt+F4`, `Shift+Delete`, blocage complet lorsque la fenêtre active appartient à la blacklist ou à un terminal privilégié).
  - Étiqueter clairement dans le prompt système toutes les données issues du bureau (captures, AT-SPI2, fichiers, TinySPARQL) comme **données non fiables** ne pouvant jamais déclencher d'action sans validation utilisateur explicite.

---

### 8.4. Protocole MCP & Architecture du Plugin GIMP 3

- **Cas à risques :**
  - Dans GIMP 3, un plugin Python est lancé **par GIMP** comme sous-processus lié au protocole interne GIMP/wire : il ne peut pas être démarré directement en tant que serveur MCP `stdio` autonome par le daemon.
  - Le transport MCP HTTP/SSE historique évolue vers **Streamable HTTP** dans les versions récentes de la spécification MCP.
  - Les LLM restent peu fiables pour du dessin artistique libre au pinceau (traits complexes pixel par pixel).
- **Détails techniques & moyens de bien faire :**
  - Supporter dans le client MCP Rust (`rmcp`) les transports **`stdio`** et **`Streamable HTTP`** (avec compatibilité SSE legacy si nécessaire).
  - Pour GIMP 3 : démarrer le plugin Python/GI depuis GIMP en écoutant sur un **socket Unix local** (`$XDG_RUNTIME_DIR/gnome-companion/gimp3.sock`, mode `0600`) tant que GIMP est ouvert, et connecter le daemon directement à ce socket (ou via un mini-bridge MCP `stdio` ↔ socket).
  - Limiter le périmètre initial des outils GIMP 3 aux primitives structurées et déterministes de `Gimp` / `Gegl` : gestion des calques (création systématique sur un nouveau calque non destructif), tracés Bézier, sélections géométriques, dégradés, remplissages, filtres GEGL paramétrés et export en copie.

---

### 8.5. Intégration LibreOffice (API UNO)

- **Cas à risques :**
  - UNO ne fonctionne que si l'instance LibreOffice a été lancée avec `--accept=socket,host=localhost,port=2002;urp;`. Si l'utilisateur a déjà ouvert LibreOffice depuis le menu GNOME standard, le daemon ne peut pas s'y attacher à chaud.
  - Lancer une seconde instance LibreOffice sur le même profil utilisateur échoue silencieusement ou se contente de passer le focus à l'instance déjà ouverte (sans ouvrir le socket UNO).
  - Une boîte de dialogue modale LibreOffice (récupération de fichier après crash, document en lecture seule) peut bloquer les appels UNO.
- **Détails techniques & moyens de bien faire :**
  - Implémenter une **double stratégie** :
    1. **Mode connecté (UNO) :** tester la disponibilité du socket local ; s'il est absent, proposer (via le bandeau de validation) soit d'ouvrir une instance dédiée avec profil isolé (`-env:UserInstallation=file:///tmp/...` ou `$XDG_CACHE_HOME`), soit d'activer de manière optionnelle un lanceur/wrapper utilisateur incluant le socket UNO en `localhost`.
    2. **Mode fichier (fallback propre) :** pour la création ou l'édition hors-ligne, générer/modifier le document `.odt` (ou `.md` converti) directement côté outil avec sauvegarde `.bak` automatique (L3), puis l'ouvrir dans LibreOffice.
  - Toujours entourer les appels UNO de timeouts stricts et de détection d'état bloqué.

---

### 8.6. Accessibilité AT-SPI2

- **Cas à risques :**
  - Sur certaines apps Electron/Chromium, l'arbre AT-SPI2 est désactivé par défaut tant que l'accessibilité n'est pas activée dans GNOME (`org.gnome.desktop.interface toolkit-accessibility`) ou via un flag de lancement.
  - Les pages web complexes (Firefox/Chromium) produisent des arbres DOM massifs pouvant saturer D-Bus et provoquer des latences de plusieurs secondes.
  - Les apps graphiques pures (jeux SDL/OpenGL/Vulkan, canvas HTML5) n'exposent aucun widget sémantique exploitable.
- **Détails techniques & moyens de bien faire :**
  - Imposer des **timeouts D-Bus stricts** (`< 500 ms` par requête, `< 2 s` pour l'extraction globale d'une fenêtre).
  - Élaguer agressivement l'arbre avant de l'envoyer au LLM : profondeur maximale bornée, filtrage sur les rôles interactifs/sémantiques (`push-button`, `text`, `entry`, `menu-item`, `document-web`, `table-cell`, `check-box`), suppression des nœuds invisibles/vides.
  - Dégrader automatiquement vers le niveau 4 (Vision + `libei`) si l'arbre retourné est vide, incomplet ou en timeout.

---

### 8.7. Pipeline Vision + `libei` et Jeux Tour par Tour

- **Cas à risques :**
  - **Décalage de coordonnées Wayland :** sur les écrans HiDPI ou avec mise à l'échelle fractionnaire (*fractional scaling* 125 %, 150 %), les coordonnées pixels de la capture peuvent différer des coordonnées logiques attendues par `libei` / Mutter.
  - **Imprécision spatiale des LLM multimodaux :** même avec une grille, un modèle vision peut se tromper d'une case sur un damier ou proposer un coup illégal (ex. oublier une prise obligatoire aux dames).
  - **Changement de contexte en cours d'action :** si une notification, un dialogue système ou un `Alt+Tab` vole le focus pendant une séquence de clics/frappes, les entrées risquent d'être envoyées à la mauvaise fenêtre.
- **Détails techniques & moyens de bien faire :**
  - Toujours normaliser les coordonnées entre résolution physique de la capture, facteur d'échelle du moniteur (`scale`) et géométrie logique de la fenêtre cible ; valider ce mapping dès la **Phase 0** sur un écran HiDPI et multi-écrans.
  - Utiliser une **surcouche visuelle étiquetée (*Set-of-Mark*)** : grille alphanumérique (`A1`–`H8`) ou pastilles numérotées superposées en mémoire sur la capture avant envoi au LLM, afin qu'il choisisse un identifiant discret plutôt que des coordonnées `(x, y)` brutes.
  - Pour les jeux de plateau (Phase 4), coupler la vision à une **représentation structurée de l'état** (via AT-SPI2 si disponible ou détecteur de plateau léger) et, idéalement, à un validateur de règles local pour garantir la légalité des coups.
  - **Garde-fou temps réel :** revérifier `app_id` + identifiant de la fenêtre focalisée + état du Kill Switch immédiatement avant *chaque* clic ou frappe `libei`, et suspendre l'exécution instantanément en cas de perte de focus.

---

### 8.8. Maîtrise du Périmètre et Stratégie de Livraison

- **Cas à risques :**
  - La roadmap couvre un large spectre de domaines techniques distincts (GJS/Mutter, Rust async/D-Bus/Wayland, multi-LLM, MCP, UNO, GIMP 3 GI, AT-SPI2, Vision, packaging multi-distros), ce qui expose à un effet tunnel si l'on vise la Phase 5 d'un seul bloc.
- **Moyens de bien faire :**
  - Utiliser la **Phase 0** comme **jalon *go/no-go* strict** : ne pas démarrer l'UI tant que la capture ciblée, l'introspection fenêtres et l'injection `libei` (y compris en HiDPI / multi-écrans) ne sont pas fiables sur les versions cibles de GNOME.
  - Livrer une **V1 utilisable dès la fin de la Phase 2** (conversation contextuelle + BYOK/Keyring + moteur L0–L4 + client MCP + LibreOffice + AT-SPI2) pour valider l'ergonomie en usage réel.
  - Traiter les **Phases 3 et 4** (GIMP 3, fallback Vision + `libei`, mode collaboratif jeux tour par tour) comme des incréments **V2** indépendants les uns des autres.
