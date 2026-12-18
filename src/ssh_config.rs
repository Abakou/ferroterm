//! Fichier de configuration d'OpenSSH (`~/.ssh/config`). Chaque `Host` sans
//! motif devient une session du groupe OpenSSH, qui reflète le fichier :
//! relu dès qu'il change, et modifié quand une de ces sessions l'est.
//!
//! Comme OpenSSH, la première valeur trouvée pour un réglage l'emporte, en
//! parcourant dans l'ordre tous les blocs dont un motif correspond à l'hôte
//! (`Host *`, `Host *.prod`, réglages placés avant le premier `Host`…).
//! Les blocs `Match` ne peuvent pas être évalués ici et sont ignorés, sauf
//! `Match all`. Les `Include` sont suivis.
//!
//! Réglages repris : `HostName`, `Port`, `User` et le premier `IdentityFile`.
//! Sans `IdentityFile`, la première clé par défaut d'OpenSSH qui existe
//! (`id_ed25519`, `id_ecdsa`, `id_rsa`) est proposée, comme le ferait `ssh`.
//!
//! Écriture : seules les lignes concernées changent ; commentaires, mise en
//! forme et réglages que Ferroterm ne gère pas sont gardés. Le texte obtenu
//! est relu avant d'être écrit : si OpenSSH n'y trouvait pas les valeurs
//! voulues (réglage fixé par un bloc placé plus haut…), rien n'est écrit.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// Hôte décrit par un bloc `Host`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Host {
    /// Nom donné après `Host` : il devient le nom de la session.
    pub alias: String,
    pub host: String,
    pub port: u16,
    /// Vide = demandé à la connexion.
    pub user: String,
    pub key: Option<String>,
    /// Sous-groupe dans le groupe OpenSSH de Ferroterm (`Prod/Web` ; vide =
    /// aucun), donné par l'étiquette `#@FERO GROUP=Prod/Web`.
    pub group: String,
}

/// Étiquettes Ferroterm : commentaires `#@FERO CLÉ=valeur …` placés juste
/// au-dessus d'une ligne `Host` (parmi ses commentaires, sans ligne vide).
/// En commentaire, car OpenSSH refuse tout mot-clé inconnu (toute connexion
/// échouerait). Les étiquettes inconnues sont gardées telles quelles.
const TAG_PREFIX: &str = "#@FERO";
/// Étiquette du sous-groupe : `#@FERO GROUP=Prod/Web`.
const GROUP_TAG: &str = "GROUP";
/// Nom interne du réglage tiré de `GROUP` (minuscules, comme les mots-clés).
const GROUP_OPTION: &str = "@fero:group";

/// Étiquettes d'une ligne `#@FERO CLÉ=valeur …` (clés en majuscules ; une
/// valeur avec des espaces est entre guillemets). `None` pour une autre ligne.
fn tags_of(line: &str) -> Option<Vec<(String, String)>> {
    let line = line.trim_start();
    let head = line.get(..TAG_PREFIX.len())?;
    let rest = &line[TAG_PREFIX.len()..];
    if !head.eq_ignore_ascii_case(TAG_PREFIX) || !(rest.is_empty() || rest.starts_with(char::is_whitespace)) {
        return None;
    }
    let mut tags = Vec::new();
    let mut chars = rest.chars().peekable();
    loop {
        while chars.next_if(|c| c.is_whitespace()).is_some() {}
        if chars.peek().is_none() {
            break;
        }
        let mut key = String::new();
        while let Some(c) = chars.next_if(|c| *c != '=' && !c.is_whitespace()) {
            key.push(c);
        }
        let mut value = String::new();
        if chars.next_if_eq(&'=').is_some() {
            if chars.next_if_eq(&'"').is_some() {
                for c in chars.by_ref() {
                    if c == '"' {
                        break;
                    }
                    value.push(c);
                }
            } else {
                while let Some(c) = chars.next_if(|c| !c.is_whitespace()) {
                    value.push(c);
                }
            }
        }
        if !key.is_empty() {
            tags.push((key.to_uppercase(), value));
        } else {
            // `=` isolé : ignoré.
            chars.next();
        }
    }
    Some(tags)
}

/// Ligne `#@FERO` portant ces étiquettes.
fn tags_line(indent: &str, tags: &[(String, String)]) -> String {
    let mut line = format!("{indent}{TAG_PREFIX}");
    for (key, value) in tags {
        line.push_str(&format!(" {key}={}", quote(value)));
    }
    line
}

/// Lignes `#@FERO` rattachées à la ligne `Host` d'indice `host_line` : parmi
/// les commentaires juste au-dessus, sans ligne vide entre eux.
fn tag_lines(lines: &[String], host_line: usize) -> Vec<usize> {
    let mut found = Vec::new();
    let mut i = host_line;
    while i > 0 && is_comment(&lines[i - 1]) {
        i -= 1;
        if tags_of(&lines[i]).is_some() {
            found.push(i);
        }
    }
    found.reverse();
    found
}

/// Donne le sous-groupe `group` (vide = aucun) à l'hôte de la ligne `Host`
/// `host_line`, sans toucher aux autres étiquettes.
fn set_group(lines: &mut Vec<String>, host_line: usize, group: &str) {
    let found = tag_lines(lines, host_line);
    let has_group = |i: &usize| tags_of(&lines[*i]).is_some_and(|t| t.iter().any(|(k, _)| k == GROUP_TAG));
    let target = found.iter().copied().find(has_group).or(found.first().copied());
    for &i in found.iter().rev() {
        let before = tags_of(&lines[i]).unwrap_or_default();
        let mut tags = before.clone();
        if Some(i) == target && !group.is_empty() {
            match tags.iter().position(|(k, _)| k == GROUP_TAG) {
                Some(at) => tags[at].1 = group.to_string(),
                None => tags.push((GROUP_TAG.into(), group.to_string())),
            }
            let mut seen = false;
            tags.retain(|(k, _)| k != GROUP_TAG || !std::mem::replace(&mut seen, true));
        } else {
            tags.retain(|(k, _)| k != GROUP_TAG);
        }
        if tags.is_empty() {
            lines.remove(i);
        } else if tags != before {
            lines[i] = tags_line(indent_of(&lines[i]), &tags);
        }
    }
    if target.is_none() && !group.is_empty() {
        let indent = indent_of(&lines[host_line]).to_string();
        lines.insert(host_line, tags_line(&indent, &[(GROUP_TAG.into(), group.to_string())]));
    }
}

/// Chemin de groupe propre : segments séparés par `/`, sans espaces autour.
pub fn normalize_group(group: &str) -> String {
    group.split(['/', '\\']).map(str::trim).filter(|s| !s.is_empty()).collect::<Vec<_>>().join("/")
}

/// Contenu lu : les hôtes, et les fichiers à surveiller pour relire la
/// configuration quand ils changent.
pub struct Config {
    pub hosts: Vec<Host>,
    pub files: Vec<PathBuf>,
}

/// Imbrication maximale des `Include` (comme OpenSSH) : évite les boucles.
const MAX_DEPTH: usize = 16;
const DEFAULT_KEYS: [&str; 3] = ["id_ed25519", "id_ecdsa", "id_rsa"];

fn home_dir() -> Option<PathBuf> {
    directories::BaseDirs::new().map(|d| d.home_dir().to_path_buf())
}

/// Emplacement du fichier. La variable `FERROTERM_SSH_CONFIG` permet d'en
/// choisir un autre (essais).
pub fn path() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("FERROTERM_SSH_CONFIG").filter(|p| !p.is_empty()) {
        return Some(PathBuf::from(path));
    }
    home_dir().map(|home| home.join(".ssh").join("config"))
}

/// Lit la configuration. Un fichier absent donne une liste vide ; `None` si
/// elle n'a pas pu être lue (les sessions déjà connues sont alors gardées).
pub fn load() -> Option<Config> {
    let mut doc = Document::load().ok()?;
    let hosts = doc.hosts();
    Some(Config { hosts, files: doc.watched })
}

/// Date de modification de chaque fichier (`None` s'il n'existe pas).
pub fn stamps(files: &[PathBuf]) -> Vec<Option<SystemTime>> {
    files.iter().map(|p| std::fs::metadata(p).and_then(|m| m.modified()).ok()).collect()
}

/// Modifie l'hôte `alias` (renommé si `wanted.alias` diffère).
pub fn update(alias: &str, wanted: &Host) -> Result<(), String> {
    let mut doc = Document::load()?;
    doc.update(alias, wanted)?;
    doc.save()
}

/// Ajoute un hôte.
pub fn create(wanted: &Host) -> Result<(), String> {
    let mut doc = Document::load()?;
    doc.create(wanted)?;
    doc.save()
}

/// Retire un hôte du fichier.
pub fn delete(alias: &str) -> Result<(), String> {
    let mut doc = Document::load()?;
    doc.delete(alias)?;
    doc.save()
}

/// Fichier lu (principal ou inclus), découpé en lignes.
struct File {
    path: PathBuf,
    /// Contenu lu (`None` : fichier absent).
    original: Option<String>,
    lines: Vec<String>,
    crlf: bool,
    bom: bool,
    final_newline: bool,
    /// Faux si le fichier n'est pas en UTF-8 : il n'est alors pas modifié.
    utf8: bool,
}

impl File {
    fn empty(path: PathBuf) -> Self {
        File { path, original: None, lines: Vec::new(), crlf: false, bom: false, final_newline: true, utf8: true }
    }

    fn from_text(path: PathBuf, text: String, utf8: bool) -> Self {
        let bom = text.starts_with('\u{feff}');
        let body = text.strip_prefix('\u{feff}').unwrap_or(&text);
        File {
            crlf: body.contains("\r\n"),
            final_newline: body.is_empty() || body.ends_with('\n'),
            lines: body.lines().map(str::to_string).collect(),
            bom,
            utf8,
            original: Some(text),
            path,
        }
    }

    /// `Ok(None)` : fichier absent.
    fn read(path: &Path) -> std::io::Result<Option<File>> {
        match std::fs::read(path) {
            Ok(bytes) => {
                let (text, utf8) = match String::from_utf8(bytes) {
                    Ok(text) => (text, true),
                    Err(e) => (String::from_utf8_lossy(e.as_bytes()).into_owned(), false),
                };
                Ok(Some(File::from_text(path.to_path_buf(), text, utf8)))
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// Texte à analyser (lignes séparées par `\n`, sans BOM).
    fn text(&self) -> String {
        self.lines.join("\n")
    }

    /// Texte à écrire, avec les fins de ligne et le BOM d'origine.
    fn render(&self) -> String {
        let eol = if self.crlf { "\r\n" } else { "\n" };
        let mut out = String::new();
        if self.bom {
            out.push('\u{feff}');
        }
        out.push_str(&self.lines.join(eol));
        if self.final_newline && !self.lines.is_empty() {
            out.push_str(eol);
        }
        out
    }

    fn changed(&self) -> bool {
        match &self.original {
            Some(original) => *original != self.render(),
            None => !self.lines.is_empty(),
        }
    }
}

/// Configuration chargée en mémoire, pour la lire ou la modifier.
struct Document {
    home: PathBuf,
    /// Le premier est le fichier principal ; les autres, ceux des `Include`.
    files: Vec<File>,
    /// Fichiers et dossiers dont un changement impose de relire la configuration.
    watched: Vec<PathBuf>,
}

impl Document {
    fn load() -> Result<Self, String> {
        let path = path().ok_or("Dossier personnel introuvable.")?;
        let home = home_dir().ok_or("Dossier personnel introuvable.")?;
        let main = File::read(&path)
            .map_err(|e| format!("Lecture impossible de {} : {e}", path.display()))?
            .unwrap_or_else(|| File::empty(path));
        Ok(Self::new(home, main))
    }

    fn new(home: PathBuf, main: File) -> Self {
        Document { home, watched: vec![main.path.clone()], files: vec![main] }
    }

    /// Blocs de la configuration, dans l'ordre où OpenSSH les parcourt. Les
    /// fichiers inclus sont lus au besoin.
    fn blocks(&mut self) -> Vec<Block> {
        let main_path = self.files[0].path.clone();
        let main_text = self.files[0].text();
        let home = self.home.clone();
        let files = &mut self.files;
        let watched = &mut self.watched;
        let mut include = |pattern: &str| {
            let (paths, watch) = include_paths(pattern, &home);
            for path in watch {
                if !watched.contains(&path) {
                    watched.push(path);
                }
            }
            paths
                .into_iter()
                .filter_map(|path| {
                    if let Some(file) = files.iter().find(|f| f.path == path) {
                        return Some((path, file.text()));
                    }
                    let file = File::read(&path).ok().flatten()?;
                    let text = file.text();
                    files.push(file);
                    Some((path, text))
                })
                .collect()
        };
        blocks_of(&main_path, &main_text, &mut include)
    }

    /// Hôtes décrits, avec la clé par défaut quand aucune n'est indiquée.
    fn hosts(&mut self) -> Vec<Host> {
        let blocks = self.blocks();
        let ssh_dir = self.home.join(".ssh");
        let mut hosts: Vec<Host> = aliases(&blocks).iter().map(|a| resolve(a, &blocks, &self.home)).collect();
        for host in hosts.iter_mut().filter(|h| h.key.is_none()) {
            host.key = DEFAULT_KEYS
                .iter()
                .map(|name| ssh_dir.join(name))
                .find(|p| p.is_file())
                .map(|p| p.to_string_lossy().into_owned());
        }
        hosts
    }

    fn host(&mut self, alias: &str) -> Option<Host> {
        self.hosts().into_iter().find(|h| h.alias.eq_ignore_ascii_case(alias))
    }

    fn file_index(&self, path: &Path) -> Option<usize> {
        self.files.iter().position(|f| f.path == path)
    }

    /// Bloc qui définit l'hôte, le premier dont la ligne `Host` le nomme :
    /// (fichier, numéro de la ligne `Host`).
    fn defining(&mut self, alias: &str) -> Option<(usize, usize)> {
        let blocks = self.blocks();
        let (path, line) = blocks.iter().find(|b| b.names(alias))?.origin.clone()?;
        Some((self.file_index(&path)?, line))
    }

    fn check_editable(&self, file: usize) -> Result<(), String> {
        if self.files[file].utf8 {
            Ok(())
        } else {
            Err(format!("{} n'est pas en UTF-8 : Ferroterm ne le modifie pas.", self.files[file].path.display()))
        }
    }

    fn update(&mut self, alias: &str, wanted: &Host) -> Result<(), String> {
        let gone = || format!("L'hôte « {alias} » n'est plus dans ~/.ssh/config.");
        let (file, line) = self.defining(alias).ok_or_else(gone)?;
        self.check_editable(file)?;
        if wanted.alias != alias {
            let text = &mut self.files[file].lines[line];
            let span = args(text).into_iter().find(|s| s.value.eq_ignore_ascii_case(alias)).ok_or_else(gone)?;
            text.replace_range(span.start..span.end, &quote(&wanted.alias));
        }
        self.fix_fields(file, line, wanted);
        self.check(wanted)
    }

    fn create(&mut self, wanted: &Host) -> Result<(), String> {
        self.check_editable(0)?;
        // Placé avant le premier bloc qui le concerne déjà (souvent `Host *`) :
        // sinon, les valeurs de ce bloc l'emporteraient sur les siennes.
        let blocks = self.blocks();
        let main = self.files[0].path.clone();
        let before = blocks
            .iter()
            .filter(|b| b.applies_to(&wanted.alias))
            .filter_map(|b| b.origin.as_ref())
            .filter(|(path, _)| *path == main)
            .map(|(_, line)| *line)
            .min();
        let group = normalize_group(&wanted.group);
        let mut block = Vec::new();
        if !group.is_empty() {
            block.push(tags_line("", &[(GROUP_TAG.into(), group)]));
        }
        // Indice de la ligne `Host` dans `block`.
        let mut host_offset = block.len();
        block.push(format!("Host {}", quote(&wanted.alias)));
        for field in Field::ALL {
            if matches!(field, Field::Group) {
                continue;
            }
            if matches!(field, Field::HostName) || !field.is_default(wanted) {
                if let Some(value) = field.value(wanted, &self.home) {
                    block.push(field.line("    ", &value));
                }
            }
        }
        let file = &mut self.files[0];
        let line = match before {
            Some(mut at) => {
                // Les commentaires juste au-dessus (étiquettes comprises) vont
                // avec le bloc suivant.
                while at > 0 && is_comment(&file.lines[at - 1]) {
                    at -= 1;
                }
                block.push(String::new());
                if at > 0 && !file.lines[at - 1].trim().is_empty() {
                    block.insert(0, String::new());
                    host_offset += 1;
                }
                file.lines.splice(at..at, block);
                at + host_offset
            }
            None => {
                if file.lines.last().is_some_and(|l| !l.trim().is_empty()) {
                    file.lines.push(String::new());
                }
                let at = file.lines.len();
                file.lines.extend(block);
                file.final_newline = true;
                at + host_offset
            }
        };
        self.fix_fields(0, line, wanted);
        self.check(wanted)
    }

    fn delete(&mut self, alias: &str) -> Result<(), String> {
        let blocks = self.blocks();
        // (fichier, ligne `Host`, seul nom de la ligne)
        let mut targets: Vec<(usize, usize, bool)> = Vec::new();
        for block in blocks.iter().filter(|b| b.names(alias)) {
            let Some((path, line)) = &block.origin else { continue };
            let Some(file) = self.file_index(path) else { continue };
            let only = block.patterns.as_ref().is_some_and(|p| p.len() == 1);
            if !targets.iter().any(|t| (t.0, t.1) == (file, *line)) {
                targets.push((file, *line, only));
            }
        }
        for target in &targets {
            self.check_editable(target.0)?;
        }
        // Du bas vers le haut : les numéros de ligne restants restent justes.
        targets.sort_by(|a, b| (b.0, b.1).cmp(&(a.0, a.1)));
        for (file, line, only) in targets {
            let lines = &mut self.files[file].lines;
            if only {
                remove_block(lines, line);
            } else {
                remove_arg(&mut lines[line], alias);
            }
        }
        match self.host(alias) {
            Some(_) => Err(format!("« {alias} » resterait décrit dans ~/.ssh/config, qui n'a pas été modifié.")),
            None => Ok(()),
        }
    }

    /// Ajuste les réglages du bloc pour que l'hôte prenne les valeurs voulues.
    /// Le sous-groupe vient en dernier : ses étiquettes, au-dessus de la ligne
    /// `Host`, peuvent décaler les numéros de ligne.
    fn fix_fields(&mut self, file: usize, line: usize, wanted: &Host) {
        for field in Field::ALL {
            let Some(current) = self.host(&wanted.alias) else { return };
            if field.same(&current, wanted) {
                continue;
            }
            if let Field::Group = field {
                set_group(&mut self.files[file].lines, line, &normalize_group(&wanted.group));
                continue;
            }
            if field.is_default(wanted) {
                // Valeur par défaut : retirer le réglage peut suffire.
                remove_option(&mut self.files[file].lines, line, field);
                if self.host(&wanted.alias).is_some_and(|h| field.same(&h, wanted)) {
                    continue;
                }
            }
            if let Some(value) = field.value(wanted, &self.home) {
                set_option(&mut self.files[file].lines, line, field, &value);
            }
        }
    }

    /// Vérifie que le texte modifié donne bien l'hôte voulu.
    fn check(&mut self, wanted: &Host) -> Result<(), String> {
        let Some(found) = self.host(&wanted.alias) else {
            return Err(format!("« {} » ne serait pas un hôte de ~/.ssh/config, qui n'a pas été modifié.", wanted.alias));
        };
        let problems: Vec<String> = Field::ALL
            .iter()
            .filter(|f| !f.same(&found, wanted))
            .map(|f| match f {
                Field::IdentityFile if wanted.key.is_none() => format!(
                    "sans IdentityFile, OpenSSH utilise la clé par défaut {}",
                    found.key.as_deref().unwrap_or("?")
                ),
                f => format!(
                    "{} vaudrait « {} », valeur fixée par un bloc placé plus haut (Host *, motif ou réglage global : OpenSSH garde la première valeur trouvée)",
                    f.keyword(),
                    f.shown(&found)
                ),
            })
            .collect();
        if problems.is_empty() {
            Ok(())
        } else {
            Err(format!("~/.ssh/config n'a pas été modifié : {}.", problems.join(" ; ")))
        }
    }

    /// Écrit les fichiers modifiés, après en avoir gardé une copie. Refusé si
    /// l'un d'eux a changé depuis sa lecture.
    fn save(&self) -> Result<(), String> {
        let changed: Vec<&File> = self.files.iter().filter(|f| f.changed()).collect();
        for file in &changed {
            let on_disk = File::read(&file.path)
                .map_err(|e| format!("Lecture impossible de {} : {e}", file.path.display()))?
                .and_then(|f| f.original);
            if on_disk != file.original {
                return Err(format!("{} vient d'être modifié par ailleurs : réessayez.", file.path.display()));
            }
        }
        for file in changed {
            if let Some(original) = &file.original {
                backup(&file.path, original)?;
            }
            if let Some(dir) = file.path.parent().filter(|d| !d.as_os_str().is_empty()) {
                std::fs::create_dir_all(dir).map_err(|e| format!("Création impossible de {} : {e}", dir.display()))?;
            }
            // Écrit sur place : le fichier garde ses droits (OpenSSH refuse un
            // fichier de configuration trop ouvert).
            std::fs::write(&file.path, file.render())
                .map_err(|e| format!("Écriture impossible dans {} : {e}", file.path.display()))?;
        }
        Ok(())
    }
}

/// Copie du fichier avant modification, rangée avec la configuration de
/// Ferroterm (pas à côté : un `Include conf.d/*` la lirait).
fn backup(path: &Path, text: &str) -> Result<(), String> {
    let Some(dirs) = directories::ProjectDirs::from("", "", "Ferroterm") else { return Ok(()) };
    let dir = dirs.config_dir().join("ssh-config-backup");
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "config".into());
    std::fs::create_dir_all(&dir)
        .and_then(|_| std::fs::write(dir.join(format!("{name}.bak")), text))
        .map_err(|e| format!("Copie de sauvegarde impossible dans {} : {e}", dir.display()))
}

/// Réglage d'un hôte que Ferroterm sait modifier.
#[derive(Clone, Copy)]
enum Field {
    HostName,
    User,
    Port,
    IdentityFile,
    /// Sous-groupe Ferroterm (`#@FERO GROUP=…`, au-dessus de la ligne `Host`).
    /// Toujours le dernier de [`Field::ALL`].
    Group,
}

impl Field {
    const ALL: [Field; 5] = [Field::HostName, Field::User, Field::Port, Field::IdentityFile, Field::Group];

    fn keyword(self) -> &'static str {
        match self {
            Field::HostName => "HostName",
            Field::User => "User",
            Field::Port => "Port",
            Field::IdentityFile => "IdentityFile",
            Field::Group => "#@FERO GROUP",
        }
    }

    /// Ligne du réglage dans le bloc, avec ce retrait (pas pour le sous-groupe).
    fn line(self, indent: &str, value: &str) -> String {
        format!("{indent}{} {}", self.keyword(), quote(value))
    }

    fn same(self, a: &Host, b: &Host) -> bool {
        match self {
            Field::HostName => a.host.eq_ignore_ascii_case(&b.host),
            Field::User => a.user == b.user,
            Field::Port => a.port == b.port,
            Field::IdentityFile => same_key(a.key.as_deref(), b.key.as_deref()),
            Field::Group => normalize_group(&a.group) == normalize_group(&b.group),
        }
    }

    /// Valeur qu'OpenSSH prend quand le réglage est absent.
    fn is_default(self, h: &Host) -> bool {
        match self {
            Field::HostName => h.host.eq_ignore_ascii_case(&h.alias),
            Field::User => h.user.is_empty(),
            Field::Port => h.port == 22,
            Field::IdentityFile => h.key.is_none(),
            Field::Group => normalize_group(&h.group).is_empty(),
        }
    }

    /// Valeur à écrire ; `None` : le réglage ne peut pas l'exprimer.
    fn value(self, h: &Host, home: &Path) -> Option<String> {
        match self {
            Field::HostName => Some(h.host.clone()),
            Field::User => (!h.user.is_empty()).then(|| h.user.clone()),
            Field::Port => Some(h.port.to_string()),
            Field::IdentityFile => h.key.as_deref().map(|k| config_path(k, home)),
            Field::Group => Some(normalize_group(&h.group)).filter(|g| !g.is_empty()),
        }
    }

    fn shown(self, h: &Host) -> String {
        match self {
            Field::HostName => h.host.clone(),
            Field::User => h.user.clone(),
            Field::Port => h.port.to_string(),
            Field::IdentityFile => h.key.clone().unwrap_or_default(),
            Field::Group => h.group.clone(),
        }
    }
}

fn same_key(a: Option<&str>, b: Option<&str>) -> bool {
    let norm = |k: &str| {
        let k = k.trim().replace('/', "\\");
        if cfg!(windows) { k.to_lowercase() } else { k }
    };
    match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => norm(a) == norm(b),
        _ => false,
    }
}

/// Chemin de clé tel qu'écrit dans le fichier : `~/…` sous le dossier
/// personnel, et `/` comme séparateur (une `\` peut y servir d'échappement).
fn config_path(key: &str, home: &Path) -> String {
    let key = key.trim().replace('\\', "/");
    let home = home.to_string_lossy().replace('\\', "/");
    let home = home.trim_end_matches('/');
    match key.get(..home.len()) {
        Some(start) if !home.is_empty() && start.eq_ignore_ascii_case(home) && key[home.len()..].starts_with('/') => {
            format!("~{}", &key[home.len()..])
        }
        _ => key,
    }
}

/// Valeur prête à écrire : entre guillemets si elle contient des espaces.
fn quote(value: &str) -> String {
    if value.is_empty() || value.contains(char::is_whitespace) {
        format!("\"{value}\"")
    } else {
        value.to_string()
    }
}

fn keyword_of(line: &str) -> Option<String> {
    keyword_span(line).map(|(keyword, _)| keyword)
}

fn is_comment(line: &str) -> bool {
    line.trim_start().starts_with('#')
}

/// Fin (exclue) du bloc ouvert à la ligne `start` : la ligne `Host` ou
/// `Match` suivante du même fichier.
fn block_end(lines: &[String], start: usize) -> usize {
    (start + 1..lines.len())
        .find(|i| matches!(keyword_of(&lines[*i]).as_deref(), Some("host" | "match")))
        .unwrap_or(lines.len())
}

fn remove_option(lines: &mut Vec<String>, start: usize, field: Field) {
    let keyword = field.keyword().to_lowercase();
    let end = block_end(lines, start);
    for i in (start + 1..end).rev() {
        if keyword_of(&lines[i]).as_deref() == Some(keyword.as_str()) {
            lines.remove(i);
        }
    }
}

fn indent_of(line: &str) -> &str {
    &line[..line.len() - line.trim_start().len()]
}

/// Donne `value` au réglage dans le bloc : sur sa ligne s'il y est (les
/// suivantes, sans effet, sont retirées), sinon sur une ligne ajoutée sous
/// la ligne `Host`.
fn set_option(lines: &mut Vec<String>, start: usize, field: Field, value: &str) {
    let keyword = field.keyword().to_lowercase();
    let end = block_end(lines, start);
    let found: Vec<usize> =
        (start + 1..end).filter(|i| keyword_of(&lines[*i]).as_deref() == Some(keyword.as_str())).collect();
    if let Some(&first) = found.first() {
        for &i in found[1..].iter().rev() {
            lines.remove(i);
        }
        let line = &lines[first];
        // Mise en forme de la ligne gardée (retrait, `=`…) ; seule la valeur change.
        lines[first] = match args(line).first() {
            Some(span) => line[..span.start].to_string() + &quote(value),
            None => format!("{} {}", line.trim_end(), quote(value)),
        };
    } else {
        let indent = (start + 1..end)
            .map(|i| &lines[i])
            .find(|l| keyword_of(l).is_some())
            .map(|l| indent_of(l).to_string())
            .unwrap_or_else(|| "    ".into());
        lines.insert(start + 1, field.line(&indent, value));
    }
}

/// Retire le bloc ouvert à la ligne `start` et ses étiquettes `#@FERO`, sans
/// les autres commentaires : ceux qui le suivent annoncent le bloc d'après.
fn remove_block(lines: &mut Vec<String>, start: usize) {
    let end = block_end(lines, start);
    let last = (start..end).rev().find(|i| keyword_of(&lines[*i]).is_some()).unwrap_or(start);
    lines.drain(start..=last);
    let tags = tag_lines(lines, start);
    for &i in tags.iter().rev() {
        lines.remove(i);
    }
    let start = start - tags.len();
    let blank = |lines: &[String], i: usize| lines.get(i).is_some_and(|l| l.trim().is_empty());
    // Pas deux lignes vides à la suite, ni en tête ou en fin de fichier.
    if (start == 0 || blank(lines, start - 1)) && blank(lines, start) {
        lines.remove(start);
    }
    while lines.last().is_some_and(|l| l.trim().is_empty()) {
        lines.pop();
    }
}

/// Retire un nom d'une ligne `Host` qui en porte plusieurs.
fn remove_arg(line: &mut String, alias: &str) {
    let spans = args(line);
    let Some(first) = spans.first() else { return };
    let kept: Vec<&str> =
        spans.iter().filter(|s| !s.value.eq_ignore_ascii_case(alias)).map(|s| &line[s.start..s.end]).collect();
    *line = format!("{}{}", &line[..first.start], kept.join(" "));
}

/// Fichiers désignés par un `Include` : chemin relatif à `~/.ssh`, `~`
/// développé, `*` et `?` acceptés dans le nom du fichier. Triés par nom.
/// Renvoie aussi les chemins à surveiller (pour un motif, le dossier : un
/// fichier qui y apparaît change sa date).
fn include_paths(pattern: &str, home: &Path) -> (Vec<PathBuf>, Vec<PathBuf>) {
    let ssh_dir = home.join(".ssh");
    let expanded = expand_home(pattern, home);
    let path = if Path::new(&expanded).is_absolute() { PathBuf::from(expanded) } else { ssh_dir.join(expanded) };
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    if !name.contains(['*', '?']) {
        return (vec![path.clone()], vec![path]);
    }
    let Some(dir) = path.parent() else { return (Vec::new(), Vec::new()) };
    let mut found: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .filter(|e| wildcard(&name, &e.file_name().to_string_lossy()))
        .map(|e| e.path())
        .collect();
    found.sort();
    let mut watch = vec![dir.to_path_buf()];
    watch.extend(found.iter().cloned());
    (found, watch)
}

/// Bloc de réglages : `Host` (motifs), `Match`, ou réglages globaux.
struct Block {
    /// `None` = s'applique à tous les hôtes.
    patterns: Option<Vec<String>>,
    /// `Match` non évaluable : jamais appliqué.
    skipped: bool,
    options: Vec<(String, Vec<String>)>,
    /// Ligne `Host` ou `Match` qui ouvre le bloc : fichier et numéro (depuis 0).
    origin: Option<(PathBuf, usize)>,
}

impl Block {
    fn global() -> Self {
        Block { patterns: None, skipped: false, options: Vec::new(), origin: None }
    }

    /// Même portée qu'un autre bloc, sans ses réglages.
    fn same_scope(&self) -> Self {
        Block { patterns: self.patterns.clone(), skipped: self.skipped, options: Vec::new(), origin: None }
    }

    fn applies_to(&self, alias: &str) -> bool {
        if self.skipped {
            return false;
        }
        let Some(patterns) = &self.patterns else { return true };
        let alias = alias.to_lowercase();
        let mut matched = false;
        for pattern in patterns {
            let pattern = pattern.to_lowercase();
            if let Some(negated) = pattern.strip_prefix('!') {
                if wildcard(negated, &alias) {
                    return false;
                }
            } else if wildcard(&pattern, &alias) {
                matched = true;
            }
        }
        matched
    }

    /// Vrai si la ligne `Host` du bloc nomme l'hôte (sans motif).
    fn names(&self, alias: &str) -> bool {
        !self.skipped
            && self.origin.is_some()
            && self.patterns.iter().flatten().any(|p| concrete(p) && p.eq_ignore_ascii_case(alias))
    }
}

fn concrete(pattern: &str) -> bool {
    !pattern.contains(['*', '?', '!'])
}

/// Hôtes décrits par `text`. `include` renvoie, pour l'argument d'un
/// `Include`, les fichiers désignés et leur contenu.
#[cfg(test)]
fn parse(text: &str, home: &Path, include: &mut dyn FnMut(&str) -> Vec<(PathBuf, String)>) -> Vec<Host> {
    let blocks = blocks_of(Path::new(""), text, include);
    aliases(&blocks).iter().map(|alias| resolve(alias, &blocks, home)).collect()
}

fn blocks_of(path: &Path, text: &str, include: &mut dyn FnMut(&str) -> Vec<(PathBuf, String)>) -> Vec<Block> {
    let mut blocks = vec![Block::global()];
    read_blocks(text, path, &mut blocks, include, 0);
    blocks
}

/// Noms d'hôtes (sans motif), dans l'ordre du fichier.
fn aliases(blocks: &[Block]) -> Vec<String> {
    let mut aliases: Vec<String> = Vec::new();
    for block in blocks.iter().filter(|b| !b.skipped) {
        for pattern in block.patterns.iter().flatten() {
            if concrete(pattern) && !aliases.iter().any(|a| a.eq_ignore_ascii_case(pattern)) {
                aliases.push(pattern.clone());
            }
        }
    }
    aliases
}

fn read_blocks(
    text: &str,
    path: &Path,
    blocks: &mut Vec<Block>,
    include: &mut dyn FnMut(&str) -> Vec<(PathBuf, String)>,
    depth: usize,
) {
    // Étiquettes `#@FERO` lues dans les commentaires au-dessus de la prochaine
    // ligne `Host` ou `Match` ; une ligne vide ou un réglage les fait oublier.
    let mut tags: Vec<(String, Vec<String>)> = Vec::new();
    for (index, line) in text.lines().enumerate() {
        if let Some(found) = tags_of(line) {
            let groups = found.into_iter().filter(|(key, _)| key == GROUP_TAG).map(|(_, v)| normalize_group(&v));
            tags.extend(groups.filter(|g| !g.is_empty()).map(|g| (GROUP_OPTION.to_string(), vec![g])));
            continue;
        }
        if is_comment(line) {
            continue;
        }
        let Some((keyword, args)) = split_line(line) else {
            tags.clear();
            continue;
        };
        let origin = Some((path.to_path_buf(), index));
        let tagged = std::mem::take(&mut tags);
        match keyword.as_str() {
            "host" => blocks.push(Block { patterns: Some(args), skipped: false, options: tagged, origin }),
            "match" => {
                let all = args.len() == 1 && args[0].eq_ignore_ascii_case("all");
                blocks.push(Block { patterns: None, skipped: !all, options: tagged, origin });
            }
            "include" if depth < MAX_DEPTH => {
                // Après l'Include, la suite du fichier reprend le bloc d'avant.
                let previous = blocks.last().map(Block::same_scope);
                for pattern in &args {
                    for (included, content) in include(pattern) {
                        read_blocks(&content, &included, blocks, include, depth + 1);
                    }
                }
                if let Some(scope) = previous {
                    blocks.push(scope);
                }
            }
            _ => {
                if let Some(block) = blocks.last_mut() {
                    block.options.push((keyword, args));
                }
            }
        }
    }
}

/// Réglages d'un hôte : la première valeur trouvée l'emporte.
fn resolve(alias: &str, blocks: &[Block], home: &Path) -> Host {
    let mut hostname = None;
    let mut port = None;
    let mut user = None;
    let mut key = None;
    let mut group = None;
    for block in blocks.iter().filter(|b| b.applies_to(alias)) {
        for (keyword, args) in &block.options {
            let Some(value) = args.first() else { continue };
            let slot = match keyword.as_str() {
                "hostname" => &mut hostname,
                "port" => &mut port,
                "user" => &mut user,
                "identityfile" => &mut key,
                GROUP_OPTION => &mut group,
                _ => continue,
            };
            if slot.is_none() {
                *slot = Some(value.clone());
            }
        }
    }
    let host = hostname.map(|h| expand_tokens(&h, &[('h', alias)])).unwrap_or_else(|| alias.to_string());
    let user = user.unwrap_or_default();
    let home_text = home.to_string_lossy();
    let key = key.filter(|k| !k.eq_ignore_ascii_case("none")).map(|k| {
        let expanded = expand_tokens(&expand_home(&k, home), &[('d', &home_text), ('h', &host), ('r', &user)]);
        native_separators(expanded)
    });
    Host {
        alias: alias.to_string(),
        port: port.and_then(|p| p.parse().ok()).filter(|p| *p != 0).unwrap_or(22),
        host,
        user,
        key,
        group: group.unwrap_or_default(),
    }
}

/// Mot-clé (en minuscules) et arguments d'une ligne ; `None` pour une ligne
/// vide ou un commentaire. Le mot-clé peut être suivi de `=`.
fn split_line(line: &str) -> Option<(String, Vec<String>)> {
    let (keyword, _) = keyword_span(line)?;
    Some((keyword, args(line).into_iter().map(|s| s.value).collect()))
}

/// Mot-clé (en minuscules) et position où commencent ses arguments.
fn keyword_span(line: &str) -> Option<(String, usize)> {
    let start = line.len() - line.trim_start().len();
    let body = &line[start..];
    if body.trim_end().is_empty() || body.starts_with('#') {
        return None;
    }
    let len = body.find(|c: char| c.is_whitespace() || c == '=').unwrap_or(body.len());
    let skip_spaces = |pos: usize| pos + line[pos..].len() - line[pos..].trim_start().len();
    let mut pos = skip_spaces(start + len);
    if line[pos..].starts_with('=') {
        pos = skip_spaces(pos + 1);
    }
    Some((body[..len].to_lowercase(), pos))
}

/// Argument d'une ligne et sa place (octets, guillemets compris).
struct Span {
    start: usize,
    end: usize,
    value: String,
}

/// Arguments séparés par des espaces ; les guillemets regroupent.
fn args(line: &str) -> Vec<Span> {
    let Some((_, pos)) = keyword_span(line) else { return Vec::new() };
    let mut spans = Vec::new();
    let mut current = String::new();
    let mut quoted = false;
    let mut begin: Option<usize> = None;
    for (offset, c) in line[pos..].char_indices() {
        let i = pos + offset;
        match c {
            '"' => {
                quoted = !quoted;
                begin.get_or_insert(i);
            }
            c if c.is_whitespace() && !quoted => {
                if let Some(start) = begin.take() {
                    spans.push(Span { start, end: i, value: std::mem::take(&mut current) });
                }
            }
            c => {
                current.push(c);
                begin.get_or_insert(i);
            }
        }
    }
    if let Some(start) = begin {
        spans.push(Span { start, end: line.len(), value: current });
    }
    spans
}

/// `*` (n'importe quelle suite) et `?` (un caractère).
fn wildcard(pattern: &str, text: &str) -> bool {
    let pattern: Vec<char> = pattern.chars().collect();
    let text: Vec<char> = text.chars().collect();
    let (mut p, mut t) = (0, 0);
    let mut star: Option<(usize, usize)> = None;
    while t < text.len() {
        if p < pattern.len() && (pattern[p] == '?' || pattern[p] == text[t]) {
            p += 1;
            t += 1;
        } else if p < pattern.len() && pattern[p] == '*' {
            star = Some((p, t));
            p += 1;
        } else if let Some((sp, st)) = star {
            p = sp + 1;
            t = st + 1;
            star = Some((sp, st + 1));
        } else {
            return false;
        }
    }
    pattern[p..].iter().all(|c| *c == '*')
}

fn expand_home(path: &str, home: &Path) -> String {
    match path.strip_prefix('~') {
        Some(rest) if rest.is_empty() || rest.starts_with(['/', '\\']) => format!("{}{rest}", home.to_string_lossy()),
        _ => path.to_string(),
    }
}

/// Remplace les jetons `%x` connus ; `%%` donne `%`.
fn expand_tokens(text: &str, tokens: &[(char, &str)]) -> String {
    let mut out = String::new();
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c != '%' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('%') => out.push('%'),
            Some(t) => match tokens.iter().find(|(k, _)| *k == t) {
                Some((_, value)) => out.push_str(value),
                None => {
                    out.push('%');
                    out.push(t);
                }
            },
            None => out.push('%'),
        }
    }
    out
}

fn native_separators(path: String) -> String {
    if cfg!(windows) { path.replace('/', "\\") } else { path }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hosts(text: &str) -> Vec<Host> {
        parse(text, Path::new("/home/moi"), &mut |_| Vec::new())
    }

    fn key(path: &str) -> Option<String> {
        Some(native_separators(path.to_string()))
    }

    #[test]
    fn concrete_hosts_become_sessions() {
        let found = hosts(
            "# commentaire\n\
             Host web db\n\
             \x20   HostName %h.example.com\n\
             \x20   User admin\n\
             Host *.prod !secret.prod\n\
             \x20   Port 2222\n\
             Host bastion\n\
             \x20   HostName=10.0.0.1\n\
             \x20   Port = 2200\n\
             \x20   IdentityFile \"~/.ssh/id bastion\"\n\
             Host *\n\
             \x20   User root\n\
             \x20   IdentityFile %d/.ssh/id_ed25519\n",
        );
        assert_eq!(
            found,
            vec![
                Host {
                    alias: "web".into(),
                    host: "web.example.com".into(),
                    port: 22,
                    user: "admin".into(),
                    key: key("/home/moi/.ssh/id_ed25519"),
                    group: String::new(),
                },
                Host {
                    alias: "db".into(),
                    host: "db.example.com".into(),
                    port: 22,
                    user: "admin".into(),
                    key: key("/home/moi/.ssh/id_ed25519"),
                    group: String::new(),
                },
                Host {
                    alias: "bastion".into(),
                    host: "10.0.0.1".into(),
                    port: 2200,
                    user: "root".into(),
                    key: key("/home/moi/.ssh/id bastion"),
                    group: String::new(),
                },
            ]
        );
    }

    #[test]
    fn first_value_wins_and_patterns_apply() {
        let found = hosts(
            "Port 2022\n\
             Host app.prod\n\
             \x20   User deploy\n\
             Host *.prod\n\
             \x20   User ignored\n\
             \x20   Port 2222\n\
             Host secret.prod\n\
             Host *.prod !secret.prod\n\
             \x20   IdentityFile ~/.ssh/prod\n",
        );
        assert_eq!(found[0].alias, "app.prod");
        assert_eq!((found[0].user.as_str(), found[0].port), ("deploy", 2022));
        assert_eq!(found[0].key, key("/home/moi/.ssh/prod"));
        assert_eq!(found[1].alias, "secret.prod");
        assert_eq!(found[1].key, None);
    }

    #[test]
    fn match_blocks_are_ignored() {
        let found = hosts(
            "Host srv\n\
             Match exec \"true\"\n\
             \x20   User nobody\n\
             Match all\n\
             \x20   User everyone\n",
        );
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].user, "everyone");
    }

    #[test]
    fn includes_are_followed_in_place() {
        let mut include = |pattern: &str| match pattern {
            "conf.d/*" => vec![(PathBuf::from("a"), "Host inner\n  User included\n".to_string())],
            _ => Vec::new(),
        };
        let found = parse(
            "Host outer\n  Include conf.d/*\n  Port 2222\nHost last\n",
            Path::new("/home/moi"),
            &mut include,
        );
        let names: Vec<_> = found.iter().map(|h| h.alias.as_str()).collect();
        assert_eq!(names, ["outer", "inner", "last"]);
        assert_eq!(found[1].user, "included");
        // Le réglage qui suit l'Include revient au bloc « outer ».
        assert_eq!((found[0].port, found[1].port), (2222, 22));
    }

    #[test]
    fn wildcards() {
        assert!(wildcard("*.prod", "app.prod"));
        assert!(wildcard("web?", "web1"));
        assert!(!wildcard("web?", "web12"));
        assert!(wildcard("*", ""));
        assert!(wildcard("a*b*c", "axxbyyc"));
        assert!(!wildcard("a*b", "ac"));
    }

    fn doc(text: &str) -> Document {
        Document::new(PathBuf::from("/home/moi"), File::from_text(PathBuf::from("config"), text.to_string(), true))
    }

    fn host(alias: &str, host: &str, port: u16, user: &str, key: Option<&str>) -> Host {
        Host {
            alias: alias.into(),
            host: host.into(),
            port,
            user: user.into(),
            key: key.map(str::to_string),
            group: String::new(),
        }
    }

    fn in_group(mut host: Host, group: &str) -> Host {
        host.group = group.into();
        host
    }

    #[test]
    fn tags_are_parsed() {
        assert_eq!(
            tags_of("  #@fero group=\"Clients Prod/Web\" OWNER=moi  VIDE= X"),
            Some(vec![
                ("GROUP".into(), "Clients Prod/Web".into()),
                ("OWNER".into(), "moi".into()),
                ("VIDE".into(), String::new()),
                ("X".into(), String::new()),
            ])
        );
        assert_eq!(tags_of("#@FERO"), Some(Vec::new()));
        assert_eq!(tags_of("#@FEROX GROUP=a"), None);
        assert_eq!(tags_of("# @FERO GROUP=a"), None);
        assert_eq!(tags_line("  ", &[("GROUP".into(), "a b".into()), ("K".into(), "v".into())]), "  #@FERO GROUP=\"a b\" K=v");
    }

    #[test]
    fn groups_come_from_tags_above_host() {
        let found = hosts(
            "#@FERO GROUP=\"Prod / Web\" OWNER=moi\n\
             Host a\n\
             \x20 HostName x\n\
             # commentaire\n\
             #@fero group=Prod\n\
             # autre commentaire\n\
             Host *.prod\n\
             Host b.prod\n\
             #@FERO GROUP=Perdu\n\
             \n\
             Host c\n\
             #@FERO GROUP=Perdu\n\
             \x20 User moi\n\
             Host d\n",
        );
        let groups: Vec<_> = found.iter().map(|h| (h.alias.as_str(), h.group.as_str())).collect();
        assert_eq!(groups, [("a", "Prod/Web"), ("b.prod", "Prod"), ("c", ""), ("d", "")]);
    }

    #[test]
    fn groups_are_written_as_tags() {
        let mut d = doc("#250-91 commentaire\nHost a\n  HostName x\n\nHost b\n  HostName y\n");
        d.update("a", &in_group(host("a", "x", 22, "", None), "GITLAB")).unwrap();
        assert_eq!(d.files[0].render(), "#250-91 commentaire\n#@FERO GROUP=GITLAB\nHost a\n  HostName x\n\nHost b\n  HostName y\n");
        d.update("a", &in_group(host("a", "x", 22, "", None), "Clients Prod")).unwrap();
        assert_eq!(
            d.files[0].render(),
            "#250-91 commentaire\n#@FERO GROUP=\"Clients Prod\"\nHost a\n  HostName x\n\nHost b\n  HostName y\n"
        );
        d.update("a", &host("a", "x", 22, "", None)).unwrap();
        assert_eq!(d.files[0].render(), "#250-91 commentaire\nHost a\n  HostName x\n\nHost b\n  HostName y\n");

        // Les autres étiquettes restent.
        let mut d = doc("#@FERO OWNER=moi GROUP=A\nHost a\n  HostName x\n");
        d.update("a", &in_group(host("a", "x", 22, "", None), "B/C")).unwrap();
        assert_eq!(d.files[0].render(), "#@FERO OWNER=moi GROUP=B/C\nHost a\n  HostName x\n");
        d.update("a", &host("a", "x", 22, "", None)).unwrap();
        assert_eq!(d.files[0].render(), "#@FERO OWNER=moi\nHost a\n  HostName x\n");

        // Création, puis suppression : les étiquettes partent avec le bloc.
        let text = "Host a\n  HostName x\n\n# Par défaut\nHost *\n  User root\n";
        let mut d = doc(text);
        d.create(&in_group(host("n", "z", 22, "root", None), "Clients/X")).unwrap();
        assert_eq!(
            d.files[0].render(),
            "Host a\n  HostName x\n\n#@FERO GROUP=Clients/X\nHost n\n    HostName z\n    User root\n\n# Par défaut\nHost *\n  User root\n"
        );
        d.delete("n").unwrap();
        assert_eq!(d.files[0].render(), text);
    }

    #[test]
    fn update_changes_only_the_lines_concerned() {
        let mut d = doc(
            "# Serveurs\r\n\
             Host web\r\n\
             \x20 HostName 10.0.0.1\r\n\
             \x20 User admin\r\n\
             \x20 PubkeyAcceptedAlgorithms rsa-sha2-256\r\n\
             \r\n\
             Host db\r\n\
             \x20 HostName 10.0.0.2\r\n",
        );
        d.update("web", &host("web", "10.0.0.9", 2222, "deploy", Some("/home/moi/.ssh/id web"))).unwrap();
        assert_eq!(
            d.files[0].render(),
            "# Serveurs\r\n\
             Host web\r\n\
             \x20 IdentityFile \"~/.ssh/id web\"\r\n\
             \x20 Port 2222\r\n\
             \x20 HostName 10.0.0.9\r\n\
             \x20 User deploy\r\n\
             \x20 PubkeyAcceptedAlgorithms rsa-sha2-256\r\n\
             \r\n\
             Host db\r\n\
             \x20 HostName 10.0.0.2\r\n"
        );
        // Sans changement, le texte reste identique.
        let mut d = doc("Host web\n  HostName 10.0.0.1\n");
        d.update("web", &host("web", "10.0.0.1", 22, "", None)).unwrap();
        assert!(!d.files[0].changed());
    }

    #[test]
    fn rename_in_a_shared_line_and_back_to_defaults() {
        let mut d = doc("Host web db\n    HostName %h.example.com\n    User admin\n    Port 2222\n");
        d.update("web", &host("www", "www.example.com", 22, "", None)).unwrap();
        assert_eq!(d.files[0].render(), "Host www db\n    HostName %h.example.com\n");
    }

    #[test]
    fn values_fixed_higher_up_are_refused() {
        let text = "Host *\n    User root\nHost web\n    HostName 1.2.3.4\n";
        let error = doc(text).update("web", &host("web", "1.2.3.4", 22, "", None)).unwrap_err();
        assert!(error.contains("User"), "{error}");
        let error = doc(text).update("web", &host("web", "1.2.3.4", 22, "admin", None)).unwrap_err();
        assert!(error.contains("root"), "{error}");
    }

    #[test]
    fn create_goes_before_the_blocks_that_apply() {
        let mut d = doc("Host a\n    HostName 1.1.1.1\n\n# Par défaut\nHost *\n    User root\n");
        d.create(&host("b", "2.2.2.2", 22, "moi", None)).unwrap();
        assert_eq!(
            d.files[0].render(),
            "Host a\n    HostName 1.1.1.1\n\nHost b\n    HostName 2.2.2.2\n    User moi\n\n# Par défaut\nHost *\n    User root\n"
        );
        let mut d = doc("Host a\n    HostName 1.1.1.1");
        d.create(&host("c", "9.9.9.9", 2200, "", Some("/srv/cle"))).unwrap();
        assert_eq!(
            d.files[0].render(),
            "Host a\n    HostName 1.1.1.1\n\nHost c\n    HostName 9.9.9.9\n    Port 2200\n    IdentityFile /srv/cle\n"
        );
        let mut d = doc("");
        d.create(&host("x", "x", 22, "", None)).unwrap();
        assert_eq!(d.files[0].render(), "Host x\n    HostName x\n");
    }

    #[test]
    fn delete_removes_the_block_or_the_name() {
        let mut d = doc(
            "# KYA\nHost one\n  HostName 1.1.1.1\n\n#commentaire de two\nHost two three\n  HostName 2.2.2.2\n\nHost four\n  HostName 4.4.4.4\n",
        );
        d.delete("one").unwrap();
        d.delete("three").unwrap();
        d.delete("four").unwrap();
        assert_eq!(d.files[0].render(), "# KYA\n\n#commentaire de two\nHost two\n  HostName 2.2.2.2\n");
    }
}
