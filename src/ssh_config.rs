//! Lecture du fichier de configuration d'OpenSSH (`~/.ssh/config`) : chaque
//! `Host` sans motif devient une session, synchronisée avec le fichier.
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
    let path = path()?;
    let home = home_dir()?;
    let text = match std::fs::read(&path) {
        Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(_) => return None,
    };
    let ssh_dir = home.join(".ssh");
    let mut files = vec![path];
    let mut include = |pattern: &str| {
        let found = resolve_include(pattern, &home, &ssh_dir);
        files.extend(found.iter().map(|(p, _)| p.clone()));
        found
    };
    let mut hosts = parse(&text, &home, &mut include);
    for host in hosts.iter_mut().filter(|h| h.key.is_none()) {
        host.key = DEFAULT_KEYS
            .iter()
            .map(|name| ssh_dir.join(name))
            .find(|p| p.is_file())
            .map(|p| p.to_string_lossy().into_owned());
    }
    Some(Config { hosts, files })
}

/// Date de modification de chaque fichier (`None` s'il n'existe pas).
pub fn stamps(files: &[PathBuf]) -> Vec<Option<SystemTime>> {
    files.iter().map(|p| std::fs::metadata(p).and_then(|m| m.modified()).ok()).collect()
}

/// Fichiers désignés par un `Include` : chemin relatif à `~/.ssh`, `~`
/// développé, `*` et `?` acceptés dans le nom du fichier. Triés par nom.
fn resolve_include(pattern: &str, home: &Path, ssh_dir: &Path) -> Vec<(PathBuf, String)> {
    let expanded = expand_home(pattern, home);
    let path = if Path::new(&expanded).is_absolute() { PathBuf::from(expanded) } else { ssh_dir.join(expanded) };
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let paths = if name.contains(['*', '?']) {
        let Some(dir) = path.parent() else { return Vec::new() };
        let mut found: Vec<PathBuf> = std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
            .filter(|e| wildcard(&name, &e.file_name().to_string_lossy()))
            .map(|e| e.path())
            .collect();
        found.sort();
        found
    } else {
        vec![path]
    };
    paths
        .into_iter()
        .filter_map(|p| {
            let text = String::from_utf8_lossy(&std::fs::read(&p).ok()?).into_owned();
            Some((p, text))
        })
        .collect()
}

/// Bloc de réglages : `Host` (motifs), `Match`, ou réglages globaux.
struct Block {
    /// `None` = s'applique à tous les hôtes.
    patterns: Option<Vec<String>>,
    /// `Match` non évaluable : jamais appliqué.
    skipped: bool,
    options: Vec<(String, Vec<String>)>,
}

impl Block {
    fn global() -> Self {
        Block { patterns: None, skipped: false, options: Vec::new() }
    }

    /// Même portée qu'un autre bloc, sans ses réglages.
    fn same_scope(&self) -> Self {
        Block { patterns: self.patterns.clone(), skipped: self.skipped, options: Vec::new() }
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
}

/// Hôtes décrits par `text`. `include` renvoie, pour l'argument d'un
/// `Include`, les fichiers désignés et leur contenu.
pub fn parse(text: &str, home: &Path, include: &mut dyn FnMut(&str) -> Vec<(PathBuf, String)>) -> Vec<Host> {
    let mut blocks = vec![Block::global()];
    read_blocks(text, &mut blocks, include, 0);

    let mut aliases: Vec<String> = Vec::new();
    for block in blocks.iter().filter(|b| !b.skipped) {
        for pattern in block.patterns.iter().flatten() {
            let concrete = !pattern.contains(['*', '?', '!']);
            if concrete && !aliases.iter().any(|a| a.eq_ignore_ascii_case(pattern)) {
                aliases.push(pattern.clone());
            }
        }
    }
    aliases.into_iter().map(|alias| resolve(&alias, &blocks, home)).collect()
}

fn read_blocks(
    text: &str,
    blocks: &mut Vec<Block>,
    include: &mut dyn FnMut(&str) -> Vec<(PathBuf, String)>,
    depth: usize,
) {
    for line in text.lines() {
        let Some((keyword, args)) = split_line(line) else { continue };
        match keyword.as_str() {
            "host" => blocks.push(Block { patterns: Some(args), skipped: false, options: Vec::new() }),
            "match" => {
                let all = args.len() == 1 && args[0].eq_ignore_ascii_case("all");
                blocks.push(Block { patterns: None, skipped: !all, options: Vec::new() });
            }
            "include" if depth < MAX_DEPTH => {
                // Après l'Include, la suite du fichier reprend le bloc d'avant.
                let previous = blocks.last().map(Block::same_scope);
                for pattern in &args {
                    for (_, content) in include(pattern) {
                        read_blocks(&content, blocks, include, depth + 1);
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
    for block in blocks.iter().filter(|b| b.applies_to(alias)) {
        for (keyword, args) in &block.options {
            let Some(value) = args.first() else { continue };
            let slot = match keyword.as_str() {
                "hostname" => &mut hostname,
                "port" => &mut port,
                "user" => &mut user,
                "identityfile" => &mut key,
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
    }
}

/// Mot-clé (en minuscules) et arguments d'une ligne ; `None` pour une ligne
/// vide ou un commentaire. Le mot-clé peut être suivi de `=`.
fn split_line(line: &str) -> Option<(String, Vec<String>)> {
    let line = line.trim();
    if line.is_empty() || line.starts_with('#') {
        return None;
    }
    let end = line.find(|c: char| c.is_whitespace() || c == '=').unwrap_or(line.len());
    let keyword = line[..end].to_lowercase();
    let rest = line[end..].trim_start();
    let rest = rest.strip_prefix('=').unwrap_or(rest);
    Some((keyword, split_args(rest)))
}

/// Arguments séparés par des espaces ; les guillemets regroupent.
fn split_args(text: &str) -> Vec<String> {
    let mut args = Vec::new();
    let mut current = String::new();
    let mut quoted = false;
    let mut started = false;
    for c in text.chars() {
        match c {
            '"' => {
                quoted = !quoted;
                started = true;
            }
            c if c.is_whitespace() && !quoted => {
                if started {
                    args.push(std::mem::take(&mut current));
                    started = false;
                }
            }
            c => {
                current.push(c);
                started = true;
            }
        }
    }
    if started {
        args.push(current);
    }
    args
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
                },
                Host {
                    alias: "db".into(),
                    host: "db.example.com".into(),
                    port: 22,
                    user: "admin".into(),
                    key: key("/home/moi/.ssh/id_ed25519"),
                },
                Host {
                    alias: "bastion".into(),
                    host: "10.0.0.1".into(),
                    port: 2200,
                    user: "root".into(),
                    key: key("/home/moi/.ssh/id bastion"),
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
}
