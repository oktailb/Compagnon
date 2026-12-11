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
  - Découverte et chargement dynamique de serveurs MCP locaux (`stdio`) ou HTTP/SSE déclarés dans `~/.config/gnome-companion/mcp.json`.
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
| **Extension GNOME** | GJS (JavaScript ESM) + Clutter/St | Seul langage natif supporté par GNOME Shell. Doit rester `< 1 500` lignes. |
| **IPC Extension ↔ Daemon** | D-Bus (`org.gnome.Companion.*`) | Standard natif GNOME, typage fort, asynchrone, gestion propre des signaux. |
| **Daemon Principal** | Rust (`tokio`, `zbus`, `reqwest`, `rmcp`) | Faible empreinte mémoire, binaire unique facile à packager, sécurité mémoire, excellent écosystème D-Bus (`zbus`) et async. |
| **Secrets** | `oo7` (Rust) / `libsecret` | Intégration native au GNOME Keyring et au portail Secret (compatible Flatpak). |
| **Accessibilité** | `atspi` (crate Rust sur D-Bus) | Accès direct à l'arbre AT-SPI2 sans couche Python lourde. |
| **Injection d'entrées** | `reis` (`libei`) + fallback `Clutter.VirtualInputDevice` | Respecte l'architecture de sécurité Wayland moderne. |
| **Plugins Applicatifs** | Python 3 (GIMP 3 GObject Introspection, LibreOffice UNO) | Écosystème natif de scriptage de GIMP 3 et LibreOffice, exposés en serveurs MCP `stdio`. |

---

## 7. Roadmap de Développement

La feuille de route est conçue de manière incrémentale : chaque phase produit un outil utilisable et testable en conditions réelles.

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
- Client MCP intégré au daemon (support `stdio` et SSE) permettant de brancher n'importe quel serveur MCP existant.
- Connecteur LibreOffice (UNO) exposé comme outil interne ou serveur MCP : lancer Writer/Impress, créer un document, insérer du texte structuré.
- Intégration AT-SPI2 : lire l'arbre d'accessibilité de la fenêtre active et cibler des widgets par rôle/nom.

**Critère de validation :** le cas d'usage « Ouvre LibreOffice Writer et écris un poème » fonctionne de bout en bout avec validation utilisateur et sans simulation de souris.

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
