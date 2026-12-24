//! Sessions (SSH ou FTP) enregistrées et leur stockage sur disque (JSON).

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// Protocole d'une session.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Protocol {
    /// Terminal, explorateur SFTP et supervision.
    #[default]
    Ssh,
    /// Explorateur de fichiers seul, sans terminal, par SSH.
    Sftp,
    /// Explorateur de fichiers seul, sans terminal.
    Ftp,
}

impl Protocol {
    fn is_ssh(&self) -> bool {
        *self == Protocol::Ssh
    }
}

/// Chiffrement d'une session FTP.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum FtpTls {
    /// TLS explicite (AUTH TLS) si le serveur le propose, FTP en clair sinon
    /// (comme FileZilla).
    #[default]
    Auto,
    /// TLS explicite obligatoire : pas de repli en clair.
    Required,
    /// TLS dès la connexion (port 990 en général).
    Implicit,
    /// FTP en clair : mot de passe et fichiers circulent sans chiffrement.
    Off,
}

impl FtpTls {
    pub const ALL: [FtpTls; 4] = [FtpTls::Auto, FtpTls::Required, FtpTls::Implicit, FtpTls::Off];

    pub fn label(self) -> &'static str {
        match self {
            FtpTls::Auto => "TLS si disponible (recommandé)",
            FtpTls::Required => "TLS explicite obligatoire (FTPS)",
            FtpTls::Implicit => "TLS implicite (FTPS, port 990)",
            FtpTls::Off => "Aucun (FTP en clair)",
        }
    }
}

/// Réglages propres aux sessions FTP.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct FtpOptions {
    #[serde(default)]
    pub tls: FtpTls,
    /// Mode actif (le serveur se connecte au client) ; passif par défaut.
    #[serde(default)]
    pub active_mode: bool,
}

impl FtpOptions {
    fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Session {
    pub id: u64,
    pub name: String,
    /// Dossier de rangement, segments séparés par `/`. Vide = racine.
    #[serde(default)]
    pub folder: String,
    /// Absent des anciens fichiers : SSH.
    #[serde(default, skip_serializing_if = "Protocol::is_ssh")]
    pub protocol: Protocol,
    /// Réglages FTP, communs à tous les profils (ignorés en SSH).
    #[serde(default, skip_serializing_if = "FtpOptions::is_default")]
    pub ftp: FtpOptions,
    pub host: String,
    pub port: u16,
    /// Vide = demandé à la connexion.
    #[serde(default)]
    pub username: String,
    /// Clé privée OpenSSH. `None` = authentification par mot de passe.
    #[serde(default)]
    pub key_path: Option<String>,
    /// Profils de connexion, dans l'ordre d'affichage (vide = le seul profil
    /// principal). Les champs ci-dessus sont ceux du profil actif, et font foi
    /// pour lui : son entrée ici ne sert qu'à garder son nom et sa place.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub profiles: Vec<Profile>,
    /// Profil actif (0 = profil principal).
    #[serde(default)]
    pub profile: u64,
    /// Session lue dans `~/.ssh/config` et tenue à jour avec ce fichier.
    /// Modifiée dans Ferroterm, elle s'en détache.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub ssh_config: bool,
}

/// Profil de connexion d'une session : où et comment se connecter. Une même
/// session peut en avoir plusieurs (ex. « Principal » et « Prod »), un seul
/// étant actif à la fois.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Profile {
    /// Unique dans la session ; 0 = profil principal.
    pub id: u64,
    pub name: String,
    pub host: String,
    pub port: u16,
    #[serde(default)]
    pub username: String,
    #[serde(default)]
    pub key_path: Option<String>,
}

impl Profile {
    /// `utilisateur@hôte[:port]`, pour l'affichage ; le port est omis s'il
    /// vaut `default_port` (celui du protocole de la session).
    pub fn target(&self, default_port: u16) -> String {
        target(&self.username, &self.host, self.port, default_port)
    }
}

fn target(username: &str, host: &str, port: u16, default_port: u16) -> String {
    let user = if username.is_empty() { String::new() } else { format!("{username}@") };
    if port == default_port { format!("{user}{host}") } else { format!("{user}{host}:{port}") }
}

/// Port habituel d'un protocole.
pub fn default_port(protocol: Protocol, tls: FtpTls) -> u16 {
    match (protocol, tls) {
        (Protocol::Ssh | Protocol::Sftp, _) => 22,
        (Protocol::Ftp, FtpTls::Implicit) => 990,
        (Protocol::Ftp, _) => 21,
    }
}

/// Nom du profil créé avec chaque session.
pub const MAIN_PROFILE: &str = "Principal";

impl Session {
    /// Profil actif, d'après les champs de connexion de la session.
    pub fn active_profile(&self) -> Profile {
        Profile {
            id: self.profile,
            name: self.profile_name().to_string(),
            host: self.host.clone(),
            port: self.port,
            username: self.username.clone(),
            key_path: self.key_path.clone(),
        }
    }

    /// Nom du profil actif.
    pub fn profile_name(&self) -> &str {
        self.profiles
            .iter()
            .find(|p| p.id == self.profile)
            .map(|p| p.name.as_str())
            .unwrap_or(MAIN_PROFILE)
    }

    /// Vrai si la session a plusieurs profils (le nom du profil actif est alors affiché).
    pub fn has_profiles(&self) -> bool {
        self.profiles.len() > 1
    }

    /// Tous les profils, dans l'ordre, le profil actif à jour.
    pub fn profiles(&self) -> Vec<Profile> {
        if !self.profiles.iter().any(|p| p.id == self.profile) {
            let mut all = self.profiles.clone();
            all.insert(0, self.active_profile());
            return all;
        }
        self.profiles
            .iter()
            .map(|p| if p.id == self.profile { self.active_profile() } else { p.clone() })
            .collect()
    }

    /// Remplace les profils et active `active` (le premier s'il n'existe pas).
    pub fn set_profiles(&mut self, profiles: Vec<Profile>, active: u64) {
        let Some(current) = profiles.iter().find(|p| p.id == active).or(profiles.first()).cloned() else {
            return;
        };
        self.profile = current.id;
        self.host = current.host;
        self.port = current.port;
        self.username = current.username;
        self.key_path = current.key_path;
        // Un seul profil, principal et non renommé : rien à mémoriser.
        let plain = profiles.len() == 1 && current.id == 0 && current.name == MAIN_PROFILE;
        self.profiles = if plain { Vec::new() } else { profiles };
    }

    /// Active un autre profil. Renvoie `false` s'il n'existe pas.
    pub fn switch_profile(&mut self, id: u64) -> bool {
        let profiles = self.profiles();
        if !profiles.iter().any(|p| p.id == id) {
            return false;
        }
        self.set_profiles(profiles, id);
        true
    }

    /// Identifiant libre pour un nouveau profil.
    pub fn next_profile_id(profiles: &[Profile]) -> u64 {
        profiles.iter().map(|p| p.id + 1).max().unwrap_or(1).max(1)
    }

    /// `utilisateur@hôte[:port]` du profil actif, pour l'affichage.
    pub fn target(&self) -> String {
        target(&self.username, &self.host, self.port, self.default_port())
    }

    /// Port habituel du protocole de la session.
    pub fn default_port(&self) -> u16 {
        default_port(self.protocol, self.ftp.tls)
    }

    pub fn is_ftp(&self) -> bool {
        self.protocol == Protocol::Ftp
    }

    /// Session avec terminal (SSH) ; sinon l'explorateur de fichiers occupe l'onglet.
    pub fn has_terminal(&self) -> bool {
        self.protocol == Protocol::Ssh
    }

    /// Nom court du protocole, pour l'affichage (« FTPS » si chiffré d'office).
    pub fn protocol_label(&self) -> &'static str {
        match (self.protocol, self.ftp.tls) {
            (Protocol::Ssh, _) => "SSH",
            (Protocol::Sftp, _) => "SFTP",
            (Protocol::Ftp, FtpTls::Required | FtpTls::Implicit) => "FTPS",
            (Protocol::Ftp, _) => "FTP",
        }
    }
}

/// Macro : suite de commandes envoyée au terminal actif, une ligne à la fois.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Macro {
    pub id: u64,
    pub name: String,
    /// Une commande par ligne ; chaque ligne est suivie d'Entrée à l'exécution.
    pub commands: String,
    /// Lancée (double-clic ou Entrée), la macro est exécutée ; sinon elle est
    /// seulement posée sur la ligne de commande.
    #[serde(default, alias = "run_on_click")]
    pub auto_run: bool,
}

impl Macro {
    /// Lignes à envoyer : les lignes vides sont ignorées.
    pub fn lines(&self) -> impl Iterator<Item = &str> {
        self.commands.lines().map(|l| l.trim_end()).filter(|l| !l.trim().is_empty())
    }

    /// Octets à écrire dans le terminal : chaque ligne suivie d'un retour chariot.
    pub fn input(&self) -> Vec<u8> {
        let mut bytes = Vec::new();
        for line in self.lines() {
            bytes.extend_from_slice(line.as_bytes());
            bytes.push(b'\r');
        }
        bytes
    }

    /// Script complet, une commande par ligne.
    pub fn script(&self) -> String {
        self.lines().collect::<Vec<_>>().join("\n")
    }

    /// Texte à poser sur une seule ligne de commande sans l'exécuter : les lignes
    /// sont jointes par « ; » pour qu'aucun retour chariot ne les lance.
    /// Réservé aux shells sans collage encadré : un commentaire ou un heredoc
    /// n'a plus de sens une fois mis sur une ligne.
    pub fn command_line(&self) -> String {
        self.lines().map(str::trim).collect::<Vec<_>>().join("; ")
    }

    /// Paramètres de la macro, dans leur ordre d'apparition, chacun une seule fois.
    pub fn params(&self) -> Vec<MacroParam> {
        let mut params: Vec<MacroParam> = Vec::new();
        for (_, param) in placeholders(&self.commands) {
            match params.iter_mut().find(|p| p.name == param.name) {
                // Une valeur par défaut donnée plus loin vaut pour toutes les occurrences.
                Some(known) if known.default.is_empty() => known.default = param.default,
                Some(_) => {}
                None => params.push(param),
            }
        }
        params
    }

    /// Copie de la macro où chaque paramètre est remplacé par sa valeur
    /// (`values` : nom → valeur ; un paramètre absent prend sa valeur par défaut).
    pub fn with_values(&self, values: &[(String, String)]) -> Macro {
        let defaults = self.params();
        let value_of = |name: &str| {
            values
                .iter()
                .find(|(n, _)| n == name)
                .map(|(_, v)| v.as_str())
                .or_else(|| defaults.iter().find(|p| p.name == name).map(|p| p.default.as_str()))
                .unwrap_or("")
        };
        let mut commands = String::with_capacity(self.commands.len());
        let mut last = 0;
        for (range, param) in placeholders(&self.commands) {
            commands.push_str(&self.commands[last..range.start]);
            commands.push_str(value_of(&param.name));
            last = range.end;
        }
        commands.push_str(&self.commands[last..]);
        Macro { commands, ..self.clone() }
    }
}

/// Paramètre d'une macro, écrit `{{nom}}` ou `{{nom=valeur par défaut}}` dans ses commandes.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MacroParam {
    pub name: String,
    pub default: String,
}

/// Paramètres écrits dans `text` (`{{nom}}` ou `{{nom=défaut}}`), avec leur
/// position. Le nom est fait de lettres, chiffres et `_` (sans commencer par
/// un chiffre) ; la valeur par défaut s'arrête au premier `}}`.
pub(crate) fn placeholders(text: &str) -> Vec<(std::ops::Range<usize>, MacroParam)> {
    let mut found = Vec::new();
    let mut i = 0;
    while let Some(offset) = text[i..].find("{{") {
        let start = i + offset;
        i = start + 1;
        let body = start + 2;
        let Some(len) = text[body..].find("}}") else { break };
        let end = body + len;
        let inner = &text[body..end];
        if inner.contains('\n') {
            continue;
        }
        let (name, default) = match inner.split_once('=') {
            Some((name, default)) => (name, default),
            None => (inner, ""),
        };
        let valid = name.chars().next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
            && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
        if valid {
            found.push((start..end + 2, MacroParam { name: name.to_string(), default: default.to_string() }));
            i = end + 2;
        }
    }
    found
}

/// Onglet mémorisé pour être rouvert au prochain démarrage.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct SavedTab {
    /// Groupe d'onglets (scission), de gauche à droite à partir de 0.
    pub group: usize,
    /// Session SSH ou FTP (par id) ; `None` = terminal local.
    #[serde(default)]
    pub session: Option<u64>,
    /// Profil de connexion utilisé par l'onglet ; `None` = profil actif.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<u64>,
    /// Nom du shell local, si ce n'est pas une session SSH.
    #[serde(default)]
    pub shell: Option<String>,
    /// Onglet affiché dans son groupe.
    #[serde(default)]
    pub active: bool,
    /// Nom donné à l'onglet ; `None` = nom de la session ou du shell.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
}

/// Disposition des groupes d'onglets à l'écran.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub enum Arrangement {
    /// Côte à côte, de gauche à droite.
    #[default]
    Columns,
    /// Empilés, de haut en bas.
    Rows,
    /// En grille : des rangées empilées, chacune avec ses propres colonnes.
    Grid,
}

/// Disposition des terminaux à la fermeture : onglets, scissions, largeurs.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Workspace {
    #[serde(default)]
    pub tabs: Vec<SavedTab>,
    #[serde(default)]
    pub groups: usize,
    #[serde(default)]
    pub active_group: usize,
    /// Largeur (hauteur pour des groupes empilés) en points de chaque groupe
    /// sauf le dernier, qui prend le reste. Vide pour une grille.
    #[serde(default)]
    pub widths: Vec<f32>,
    #[serde(default)]
    pub arrangement: Arrangement,
    /// Nombre de groupes de chaque rangée, de haut en bas (groupes numérotés
    /// rangée par rangée). Vide = déduit de `arrangement`.
    #[serde(default)]
    pub rows: Vec<usize>,
}

/// Fichier d'export des sessions, relisible par « Importer des sessions ».
/// Les secrets (clés privées, mots de passe) n'y figurent que sur demande,
/// chiffrés par un mot de passe : voir [`crate::bundle`].
#[derive(Debug, Serialize, Deserialize)]
pub struct SessionExport {
    /// Toujours [`EXPORT_FORMAT`] : distingue ce fichier d'un JSON quelconque.
    pub format: String,
    pub version: u32,
    #[serde(default)]
    pub sessions: Vec<Session>,
    /// Groupes, y compris ceux qui n'ont aucune session.
    #[serde(default)]
    pub folders: Vec<String>,
    /// Secrets chiffrés. Ignoré par les versions qui ne le connaissent pas :
    /// elles importent alors les sessions seules.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secrets: Option<crate::bundle::Sealed>,
}

pub const EXPORT_FORMAT: &str = "ferroterm-sessions";

impl SessionExport {
    pub fn to_json(&self) -> anyhow::Result<String> {
        Ok(serde_json::to_string_pretty(self)?)
    }

    pub fn from_json(text: &str) -> anyhow::Result<Self> {
        let export: Self = serde_json::from_str(text.trim_start_matches('\u{feff}'))
            .map_err(|e| anyhow::anyhow!("ce fichier n'est pas un export de sessions Ferroterm ({e})"))?;
        if export.format != EXPORT_FORMAT {
            anyhow::bail!("ce fichier n'est pas un export de sessions Ferroterm");
        }
        Ok(export)
    }

    /// Remplace les chemins de clés privées (sessions et profils) d'après
    /// `paths` (chemin d'origine → chemin local).
    pub fn replace_key_paths(&mut self, paths: &std::collections::HashMap<String, String>) {
        let replace = |key: &mut Option<String>| {
            if let Some(new) = key.as_ref().and_then(|k| paths.get(k)) {
                *key = Some(new.clone());
            }
        };
        for session in &mut self.sessions {
            replace(&mut session.key_path);
            for profile in &mut session.profiles {
                replace(&mut profile.key_path);
            }
        }
    }
}

/// Groupe où sont rangées les sessions lues dans `~/.ssh/config`.
pub const SSH_CONFIG_FOLDER: &str = "OpenSSH";

/// Vrai pour le groupe [`SSH_CONFIG_FOLDER`] et ses sous-groupes.
pub fn in_ssh_config_folder(folder: &str) -> bool {
    folder.strip_prefix(SSH_CONFIG_FOLDER).is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

/// Dossier d'un hôte de `~/.ssh/config` : le groupe OpenSSH, ou ce sous-groupe.
pub fn ssh_config_folder(group: &str) -> String {
    let group = crate::ssh_config::normalize_group(group);
    if group.is_empty() { SSH_CONFIG_FOLDER.into() } else { format!("{SSH_CONFIG_FOLDER}/{group}") }
}

/// Sous-groupe (dans le groupe OpenSSH) d'un dossier ; vide hors de ce groupe.
pub fn ssh_config_group(folder: &str) -> &str {
    if !in_ssh_config_folder(folder) {
        return "";
    }
    folder[SSH_CONFIG_FOLDER.len()..].trim_start_matches('/')
}

impl Session {
    /// L'hôte de `~/.ssh/config` que décrit cette session.
    pub fn ssh_config_host(&self) -> crate::ssh_config::Host {
        crate::ssh_config::Host {
            alias: self.name.clone(),
            host: self.host.clone(),
            port: self.port,
            user: self.username.clone(),
            key: self.key_path.clone(),
            group: ssh_config_group(&self.folder).to_string(),
        }
    }
}

/// Bilan d'une synchronisation avec `~/.ssh/config`.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct SshConfigSync {
    /// Des sessions ont été ajoutées, modifiées ou retirées.
    pub changed: bool,
    /// Sessions retirées (hôte disparu du fichier).
    pub removed: Vec<u64>,
}

/// Bilan d'un import de sessions.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct ImportReport {
    /// Sessions ajoutées : (identifiant d'origine, nouvel identifiant).
    pub added: Vec<(u64, u64)>,
    /// Sessions ignorées car déjà présentes (même groupe et même nom).
    pub duplicates: usize,
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct SessionStore {
    /// Terminaux ouverts lors de la dernière utilisation.
    #[serde(default)]
    pub workspace: Workspace,
    #[serde(default)]
    pub sessions: Vec<Session>,
    /// Sessions ouvertes récemment (par id), la plus récente en premier.
    #[serde(default)]
    pub recent: Vec<u64>,
    /// Groupes créés explicitement (chemins séparés par `/`) : ils restent
    /// affichés même sans session.
    #[serde(default)]
    pub folders: Vec<String>,
    #[serde(default)]
    pub macros: Vec<Macro>,
    /// Nom du thème choisi (vide = thème par défaut).
    #[serde(default)]
    pub theme: String,
    /// Coloration des mots-clés dans les terminaux.
    #[serde(default)]
    pub highlighting: crate::highlight::Highlighting,
    /// Sessions de `~/.ssh/config` masquées : le fichier n'est ni affiché, ni suivi.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub ssh_config_disabled: bool,
    #[serde(default)]
    next_id: u64,
    #[serde(skip)]
    path: Option<PathBuf>,
}

impl SessionStore {
    /// Emplacement du fichier de sessions. La variable `FERROTERM_SESSIONS`
    /// permet d'en choisir un autre (mode portable, essais).
    pub fn default_path() -> Option<PathBuf> {
        if let Some(path) = std::env::var_os("FERROTERM_SESSIONS").filter(|p| !p.is_empty()) {
            return Some(PathBuf::from(path));
        }
        directories::ProjectDirs::from("", "", "Ferroterm")
            .map(|d| d.config_dir().join("sessions.json"))
    }

    /// Charge les sessions. En cas de fichier illisible, il est mis de côté
    /// (`sessions.json.bak`) pour ne pas être écrasé, et un avertissement est renvoyé.
    pub fn load() -> (Self, Option<String>) {
        let path = Self::default_path();
        let mut warning = None;
        let mut store = match &path {
            Some(p) if p.exists() => match std::fs::read_to_string(p)
                .map_err(anyhow::Error::from)
                .and_then(|t| Ok(serde_json::from_str::<SessionStore>(&t)?))
            {
                Ok(store) => store,
                Err(e) => {
                    let backup = p.with_extension("json.bak");
                    let _ = std::fs::copy(p, &backup);
                    warning = Some(format!(
                        "Le fichier de sessions {} est illisible ({e}). Une copie a été gardée dans {}.",
                        p.display(),
                        backup.display()
                    ));
                    Self::default()
                }
            },
            _ => Self::default(),
        };
        store.path = path;
        // Sessions et macros partagent le même compteur d'identifiants.
        let max_id = store
            .sessions
            .iter()
            .map(|s| s.id)
            .chain(store.macros.iter().map(|m| m.id))
            .max()
            .unwrap_or(0);
        store.next_id = store.next_id.max(max_id + 1);
        (store, warning)
    }

    pub fn save(&self) -> anyhow::Result<()> {
        let Some(path) = &self.path else {
            anyhow::bail!("aucun dossier de configuration disponible");
        };
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        // Écriture atomique : fichier temporaire puis renommage.
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_string_pretty(self)?)?;
        std::fs::rename(&tmp, path)?;
        Ok(())
    }

    pub fn get(&self, id: u64) -> Option<&Session> {
        self.sessions.iter().find(|s| s.id == id)
    }

    /// Place une session en tête des sessions récentes (10 au plus).
    pub fn touch_recent(&mut self, id: u64) {
        self.recent.retain(|other| *other != id);
        self.recent.insert(0, id);
        self.recent.truncate(10);
    }

    /// Sessions récentes encore existantes, la plus récente en premier.
    pub fn recent_sessions(&self) -> Vec<&Session> {
        self.recent.iter().filter_map(|id| self.get(*id)).collect()
    }

    pub fn insert(&mut self, mut session: Session) -> u64 {
        session.id = self.next_id;
        self.next_id += 1;
        let id = session.id;
        self.sessions.push(session);
        id
    }

    pub fn update(&mut self, session: Session) {
        if let Some(existing) = self.sessions.iter_mut().find(|s| s.id == session.id) {
            *existing = session;
        }
    }

    pub fn remove(&mut self, id: u64) {
        self.sessions.retain(|s| s.id != id);
    }

    /// Met le groupe [`SSH_CONFIG_FOLDER`] en accord exact avec les hôtes de
    /// `~/.ssh/config` : ajout des nouveaux, mise à jour des autres, retrait de
    /// ceux qui ont disparu. Les sessions étrangères au fichier rangées dans ce
    /// groupe remontent à la racine.
    pub fn sync_ssh_config(&mut self, hosts: &[crate::ssh_config::Host]) -> SshConfigSync {
        let mut report = SshConfigSync::default();
        for session in self.sessions.iter_mut().filter(|s| !s.ssh_config && in_ssh_config_folder(&s.folder)) {
            session.folder.clear();
            report.changed = true;
        }
        let folders = self.folders.len();
        self.folders.retain(|f| !in_ssh_config_folder(f));
        report.changed |= self.folders.len() != folders;

        let known = |alias: &str| hosts.iter().any(|h| h.alias == alias);
        let stale = |s: &Session| s.ssh_config && !known(&s.name);
        report.removed = self.sessions.iter().filter(|s| stale(s)).map(|s| s.id).collect();
        self.sessions.retain(|s| !stale(s));
        report.changed |= !report.removed.is_empty();

        for host in hosts {
            let mirror = Session {
                name: host.alias.clone(),
                folder: ssh_config_folder(&host.group),
                host: host.host.clone(),
                port: host.port,
                username: host.user.clone(),
                key_path: host.key.clone(),
                ssh_config: true,
                ..Default::default()
            };
            // Tout écart (profils, protocole, groupe…) est défait : le fichier fait foi.
            match self.sessions.iter_mut().find(|s| s.ssh_config && s.name == host.alias) {
                Some(session) => {
                    let mirror = Session { id: session.id, ..mirror };
                    if *session != mirror {
                        *session = mirror;
                        report.changed = true;
                    }
                }
                None => {
                    self.insert(mirror);
                    report.changed = true;
                }
            }
        }
        report
    }

    /// Vrai si le groupe existe : créé explicitement, ou contenant (lui ou un
    /// sous-groupe) au moins une session.
    pub fn has_folder(&self, path: &str) -> bool {
        let inside = |folder: &str| {
            folder.strip_prefix(path).is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
        };
        self.folders.iter().any(|f| inside(f)) || self.sessions.iter().any(|s| inside(&s.folder))
    }

    /// Crée un groupe vide. Renvoie `false` s'il existe déjà.
    pub fn add_folder(&mut self, path: &str) -> bool {
        if path.is_empty() || in_ssh_config_folder(path) || self.has_folder(path) {
            return false;
        }
        self.folders.push(path.to_string());
        true
    }

    /// Supprime un groupe et ses sous-groupes ; leurs sessions remontent
    /// dans le groupe parent.
    pub fn remove_folder(&mut self, path: &str) {
        if in_ssh_config_folder(path) {
            return;
        }
        let parent = path.rsplit_once('/').map(|(p, _)| p).unwrap_or("");
        let inside = |folder: &str| {
            folder.strip_prefix(path).is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
        };
        self.folders.retain(|f| !inside(f));
        for session in self.sessions.iter_mut().filter(|s| inside(&s.folder)) {
            session.folder = parent.to_string();
        }
        // Le parent ne doit pas disparaître s'il se retrouve vide.
        if !parent.is_empty() && !self.has_folder(parent) {
            self.folders.push(parent.to_string());
        }
    }

    pub fn get_macro(&self, id: u64) -> Option<&Macro> {
        self.macros.iter().find(|m| m.id == id)
    }

    /// Enregistre une macro : création si son id est inconnu (ou nul), mise à jour sinon.
    pub fn save_macro(&mut self, mut item: Macro) -> u64 {
        if let Some(existing) = self.macros.iter_mut().find(|m| m.id == item.id && item.id != 0) {
            *existing = item;
            return existing.id;
        }
        item.id = self.next_id.max(1);
        self.next_id = item.id + 1;
        let id = item.id;
        self.macros.push(item);
        id
    }

    pub fn remove_macro(&mut self, id: u64) {
        self.macros.retain(|m| m.id != id);
    }

    /// Sessions et groupes à exporter : tout (`folder` vide), ou un groupe et
    /// ses sous-groupes. Les chemins complets des groupes sont gardés.
    pub fn export(&self, folder: &str) -> SessionExport {
        let inside = |path: &str| {
            folder.is_empty()
                || path.strip_prefix(folder).is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
        };
        let mut sessions: Vec<Session> = self.sessions.iter().filter(|s| inside(&s.folder)).cloned().collect();
        sessions.sort_by(|a, b| (&a.folder, a.name.to_lowercase()).cmp(&(&b.folder, b.name.to_lowercase())));
        let mut folders: Vec<String> = self.folders.iter().filter(|f| inside(f)).cloned().collect();
        if !folder.is_empty() && !folders.iter().any(|f| f == folder) {
            folders.push(folder.to_string());
        }
        folders.sort();
        SessionExport { format: EXPORT_FORMAT.into(), version: 1, sessions, folders, secrets: None }
    }

    /// Importe un export : les groupes manquants sont créés, les sessions
    /// déjà présentes (même dossier et même nom) ignorées.
    pub fn import(&mut self, export: SessionExport) -> ImportReport {
        for folder in &export.folders {
            self.add_folder(folder);
        }
        let sessions = export
            .sessions
            .into_iter()
            .filter(|s| !s.host.trim().is_empty())
            .map(|mut s| {
                // Profils incohérents (fichier modifié à la main) : remis d'aplomb.
                let profiles = s.profiles();
                let active = s.profile;
                s.set_profiles(profiles, active);
                // Le fichier ~/.ssh/config de ce poste n'est pas celui d'origine :
                // le groupe OpenSSH ne reçoit que ses hôtes.
                s.ssh_config = false;
                if in_ssh_config_folder(&s.folder) {
                    s.folder.clear();
                }
                s
            })
            .collect();
        self.merge(sessions)
    }

    /// Ajoute les sessions qui n'existent pas déjà (même dossier et même nom).
    pub fn merge(&mut self, imported: Vec<Session>) -> ImportReport {
        let mut report = ImportReport::default();
        for session in imported {
            let exists = self
                .sessions
                .iter()
                .any(|s| s.folder == session.folder && s.name == session.name);
            if exists {
                report.duplicates += 1;
            } else {
                let original = session.id;
                let id = self.insert(session);
                report.added.push((original, id));
            }
        }
        report
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(folder: &str, name: &str) -> Session {
        Session {
            name: name.into(),
            folder: folder.into(),
            host: "example.org".into(),
            port: 22,
            ..Default::default()
        }
    }

    #[test]
    fn merge_skips_duplicates_and_assigns_ids() {
        let mut store = SessionStore::default();
        store.insert(session("prod", "web"));
        let report = store.merge(vec![
            session("prod", "web"),
            session("prod", "db"),
            session("dev", "web"),
        ]);
        assert_eq!((report.added.len(), report.duplicates), (2, 1));
        let mut ids: Vec<u64> = store.sessions.iter().map(|s| s.id).collect();
        ids.dedup();
        assert_eq!(ids.len(), 3);
    }

    #[test]
    fn folders_can_be_created_empty_and_removed() {
        let mut store = SessionStore::default();
        assert!(store.add_folder("EFB"));
        assert!(!store.add_folder("EFB"));
        assert!(store.add_folder("EFB/Prod"));
        let id = store.insert(session("EFB/Prod", "web"));
        // « EF » n'est pas un groupe : seul un segment entier compte.
        assert!(!store.has_folder("EF"));
        store.remove_folder("EFB/Prod");
        assert_eq!(store.get(id).map(|s| s.folder.as_str()), Some("EFB"));
        assert!(store.has_folder("EFB"));
        assert!(!store.has_folder("EFB/Prod"));
    }

    #[test]
    fn macro_input_sends_each_line_with_enter() {
        let item = Macro { id: 1, name: "m".into(), commands: "cd /tmp\r\n\n  ls -la  \n".into(), ..Default::default() };
        assert_eq!(item.input(), b"cd /tmp\r  ls -la\r");
    }

    #[test]
    fn macro_command_line_has_no_enter() {
        let item = Macro { id: 1, name: "m".into(), commands: "cd /tmp\r\n\n  ls -la  \n".into(), ..Default::default() };
        assert_eq!(item.command_line(), "cd /tmp; ls -la");
        assert_eq!(item.script(), "cd /tmp\n  ls -la");
    }

    #[test]
    fn macro_params_with_defaults() {
        let item = Macro {
            commands: "tar {{options=-cvf}} {{name}}.tar {{files}}\necho {{name}} done".into(),
            ..Default::default()
        };
        let names: Vec<_> = item.params().into_iter().map(|p| (p.name, p.default)).collect();
        assert_eq!(
            names,
            [("options".into(), "-cvf".into()), ("name".into(), String::new()), ("files".into(), String::new())]
        );
        let values = [("name".to_string(), "archive".to_string()), ("files".to_string(), "fichier.txt".to_string())];
        assert_eq!(item.with_values(&values).command_line(), "tar -cvf archive.tar fichier.txt; echo archive done");
    }

    #[test]
    fn shell_braces_are_not_params() {
        let item = Macro {
            commands: "echo ${HOME} {a,b} {} {{1x}} {{a b}} {name}\nawk '{print $1}'\nfind . -exec rm {} \\;".into(),
            ..Default::default()
        };
        assert!(item.params().is_empty());
        assert_eq!(item.with_values(&[]).commands, item.commands);
    }

    #[test]
    fn save_macro_creates_then_updates() {
        let mut store = SessionStore::default();
        let id = store.save_macro(Macro { name: "a".into(), commands: "ls".into(), ..Default::default() });
        assert_ne!(id, 0);
        store.save_macro(Macro { id, name: "b".into(), commands: "pwd".into(), ..Default::default() });
        assert_eq!(store.macros.len(), 1);
        assert_eq!(store.get_macro(id).map(|m| m.name.as_str()), Some("b"));
        store.remove_macro(id);
        assert!(store.macros.is_empty());
    }

    #[test]
    fn export_then_import_round_trip() {
        let mut store = SessionStore::default();
        store.add_folder("EFB/Vide");
        let web = store.insert(session("EFB/PROD", "web"));
        store.insert(session("EFB", "dev"));
        store.insert(session("Autre", "x"));
        let mut prod = store.get(web).unwrap().profiles();
        prod.push(Profile { id: 1, name: "Prod".into(), host: "prod".into(), port: 22, ..Default::default() });
        store.sessions.iter_mut().find(|s| s.id == web).unwrap().set_profiles(prod, 1);

        // Un groupe : ses sessions et sous-groupes seulement, chemins complets.
        let export = store.export("EFB");
        let names: Vec<_> = export.sessions.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, vec!["dev", "web"]);
        assert_eq!(export.folders, vec!["EFB", "EFB/Vide"]);
        assert_eq!(store.export("EF").sessions.len(), 0);

        let text = store.export("").to_json().unwrap();
        let mut other = SessionStore::default();
        other.insert(session("Autre", "x"));
        assert!(!text.contains("secrets"), "{text}");
        let report = other.import(SessionExport::from_json(&text).unwrap());
        assert_eq!((report.added.len(), report.duplicates), (2, 1));
        // Identifiants d'origine gardés pour retrouver les secrets de chaque session.
        for (original, new) in report.added {
            assert_eq!(store.get(original).map(|s| &s.name), other.get(new).map(|s| &s.name));
        }
        assert!(other.has_folder("EFB/Vide"));
        let imported = other.sessions.iter().find(|s| s.name == "web").unwrap();
        assert_eq!((imported.host.as_str(), imported.profile_name()), ("prod", "Prod"));

        assert!(SessionExport::from_json("{\"sessions\": []}").is_err());
        assert!(SessionExport::from_json("{\"format\": \"autre\", \"version\": 1}").is_err());
    }

    #[test]
    fn replace_key_paths_updates_sessions_and_profiles() {
        let mut s = session("", "x");
        s.key_path = Some("/old/id".into());
        let mut all = s.profiles();
        all.push(Profile { id: 1, name: "Prod".into(), key_path: Some("/old/id".into()), ..Default::default() });
        all.push(Profile { id: 2, name: "Autre".into(), key_path: Some("/other".into()), ..Default::default() });
        s.set_profiles(all, 0);
        let mut export =
            SessionExport { format: EXPORT_FORMAT.into(), version: 1, sessions: vec![s], folders: vec![], secrets: None };
        export.replace_key_paths(&[("/old/id".to_string(), "/new/id".to_string())].into());
        let keys: Vec<_> = export.sessions[0].profiles().into_iter().map(|p| p.key_path.unwrap()).collect();
        assert_eq!(keys, vec!["/new/id", "/new/id", "/other"]);
    }

    #[test]
    fn profiles_switch_and_keep_their_order() {
        let mut s = session("", "x");
        // Ancienne session : un seul profil, principal.
        assert_eq!(s.profile_name(), MAIN_PROFILE);
        assert!(!s.has_profiles());
        let mut all = s.profiles();
        assert_eq!(all.len(), 1);
        all.push(Profile {
            id: Session::next_profile_id(&all),
            name: "Prod".into(),
            host: "prod.example.org".into(),
            port: 2222,
            username: "deploy".into(),
            key_path: None,
        });
        s.set_profiles(all, 1);
        assert_eq!((s.profile, s.host.as_str(), s.port, s.profile_name()), (1, "prod.example.org", 2222, "Prod"));
        assert!(s.has_profiles());

        // Les champs de la session font foi pour le profil actif.
        s.username = "admin".into();
        assert!(s.switch_profile(0));
        assert_eq!((s.host.as_str(), s.profile_name()), ("example.org", MAIN_PROFILE));
        let names: Vec<_> = s.profiles().into_iter().map(|p| (p.name, p.username)).collect();
        assert_eq!(names, vec![(MAIN_PROFILE.into(), String::new()), ("Prod".into(), "admin".into())]);
        assert!(!s.switch_profile(9));

        // Retour à un seul profil principal : rien à mémoriser.
        let main = s.profiles().remove(0);
        s.set_profiles(vec![main], 0);
        assert!(s.profiles.is_empty());
    }

    #[test]
    fn target_hides_default_port() {
        let mut s = session("", "x");
        s.username = "alice".into();
        assert_eq!(s.target(), "alice@example.org");
        s.port = 2222;
        assert_eq!(s.target(), "alice@example.org:2222");

        // FTP : le port habituel dépend du chiffrement.
        s.protocol = Protocol::Ftp;
        s.port = 21;
        assert_eq!(s.target(), "alice@example.org");
        s.ftp.tls = FtpTls::Implicit;
        assert_eq!(s.target(), "alice@example.org:21");
        s.port = 990;
        assert_eq!(s.target(), "alice@example.org");
        assert_eq!(s.protocol_label(), "FTPS");

        // SFTP seul : port de SSH.
        s.protocol = Protocol::Sftp;
        assert_eq!(s.target(), "alice@example.org:990");
        s.port = 22;
        assert_eq!(s.target(), "alice@example.org");
        assert_eq!((s.protocol_label(), s.has_terminal()), ("SFTP", false));
        let json = serde_json::to_string(&s).unwrap();
        assert!(json.contains(r#""protocol":"sftp""#), "{json}");
    }

    #[test]
    fn protocol_defaults_to_ssh_and_is_omitted_from_json() {
        // Fichier écrit par une version sans FTP.
        let old: Session = serde_json::from_str(r#"{"id":1,"name":"x","host":"h","port":22}"#).unwrap();
        assert_eq!((old.protocol, old.ftp.clone()), (Protocol::Ssh, FtpOptions::default()));
        let json = serde_json::to_string(&old).unwrap();
        assert!(!json.contains("protocol") && !json.contains("ftp"), "{json}");

        let mut ftp = old;
        ftp.protocol = Protocol::Ftp;
        ftp.ftp.tls = FtpTls::Implicit;
        let json = serde_json::to_string(&ftp).unwrap();
        assert!(json.contains(r#""protocol":"ftp""#) && json.contains(r#""tls":"implicit""#), "{json}");
        assert_eq!(serde_json::from_str::<Session>(&json).unwrap(), ftp);
    }

    #[test]
    fn ssh_config_sync_follows_the_file() {
        use crate::ssh_config::Host;
        let host = |alias: &str, port: u16| Host {
            alias: alias.into(),
            host: format!("{alias}.example.com"),
            port,
            user: "admin".into(),
            key: None,
            group: String::new(),
        };
        let mut store = SessionStore::default();
        // Sessions d'avant : détachée du fichier, ou rangée à la main dans le groupe.
        store.insert(Session { name: "db".into(), folder: SSH_CONFIG_FOLDER.into(), port: 22, ..Default::default() });
        store.insert(Session { name: "tv".into(), folder: format!("{SSH_CONFIG_FOLDER}/ftp"), ..Default::default() });
        store.folders.push(format!("{SSH_CONFIG_FOLDER}/vide"));
        let report = store.sync_ssh_config(&[host("web", 22), host("db", 22), host("old", 22)]);
        assert!(report.changed);
        assert_eq!(store.sessions.len(), 5);
        assert!(store.sessions.iter().filter(|s| !s.ssh_config).all(|s| s.folder.is_empty()));
        assert!(store.sessions.iter().filter(|s| s.ssh_config).all(|s| s.folder == SSH_CONFIG_FOLDER));
        assert!(store.folders.is_empty());

        // Sans changement dans le fichier, rien ne bouge.
        assert_eq!(store.sync_ssh_config(&[host("web", 22), host("db", 22), host("old", 22)]), SshConfigSync::default());

        // Changements faits sans passer par le fichier : défaits.
        let db = store.sessions.iter().find(|s| s.ssh_config && s.name == "db").unwrap().id;
        let session = store.sessions.iter_mut().find(|s| s.id == db).unwrap();
        session.folder = "Ailleurs".into();
        session.protocol = Protocol::Sftp;
        let old = store.sessions.iter().find(|s| s.name == "old").unwrap().id;
        let report = store.sync_ssh_config(&[host("web", 22), host("db", 2222), host("new", 22)]);
        assert_eq!(report.removed, vec![old]);
        let linked: Vec<_> = store.sessions.iter().filter(|s| s.ssh_config).map(|s| s.name.as_str()).collect();
        assert_eq!(linked, ["web", "db", "new"]);
        let session = store.get(db).unwrap();
        assert_eq!((session.port, session.folder.as_str(), session.protocol), (2222, SSH_CONFIG_FOLDER, Protocol::Ssh));

        // Le groupe ne se supprime pas ; ses sous-groupes viennent du fichier seulement.
        store.remove_folder(SSH_CONFIG_FOLDER);
        assert!(store.sessions.iter().filter(|s| s.ssh_config).all(|s| s.folder == SSH_CONFIG_FOLDER));
        assert!(!store.add_folder(&format!("{SSH_CONFIG_FOLDER}/sous")));

        // Sous-groupe donné par le fichier (#@FERO GROUP=…).
        let grouped = Host { group: "Prod/Web".into(), ..host("new", 22) };
        store.sync_ssh_config(&[host("web", 22), host("db", 2222), grouped.clone()]);
        let session = store.sessions.iter().find(|s| s.name == "new").unwrap();
        assert_eq!(session.folder, format!("{SSH_CONFIG_FOLDER}/Prod/Web"));
        assert_eq!(session.ssh_config_host(), grouped);
        assert_eq!(ssh_config_group("OpenSSHX/a"), "");
    }
}
