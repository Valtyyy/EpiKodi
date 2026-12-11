//! `sources.location` for an SMB source:
//! `smb://[domain;]user@host[:port]/share[/folder…]`. Only non-secret fields
//! live here; the password is behind `credential_ref` (ADR-0010).

use std::fmt;

const DEFAULT_PORT: u16 = 445;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SmbLocation {
    pub host: String,
    pub port: u16,
    pub share: String,
    /// Folder inside the share, components without separators. Empty: the share root.
    pub folder: Vec<String>,
    pub domain: Option<String>,
    /// `None`: guest access.
    pub user: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error(
    "adresse SMB invalide ({reason}) : attendu smb://[domaine;]utilisateur@hôte[:port]/partage[/dossier]"
)]
pub struct InvalidSmbLocation {
    pub reason: &'static str,
}

fn invalid(reason: &'static str) -> InvalidSmbLocation {
    InvalidSmbLocation { reason }
}

impl SmbLocation {
    pub fn parse(location: &str) -> Result<Self, InvalidSmbLocation> {
        let rest = location
            .strip_prefix("smb://")
            .ok_or(invalid("préfixe smb:// manquant"))?;
        if rest.contains(['?', '#']) {
            return Err(invalid("paramètres non pris en charge"));
        }
        let (authority, path) = rest.split_once('/').ok_or(invalid("partage manquant"))?;

        let (userinfo, hostport) = match authority.rsplit_once('@') {
            Some((u, h)) => (Some(u), h),
            None => (None, authority),
        };
        if userinfo.is_some_and(|u| u.contains(':')) {
            // A password in the URL would end up in SQLite (C7).
            return Err(invalid("mot de passe interdit dans l'adresse"));
        }
        let (domain, user) = match userinfo {
            None => (None, None),
            Some(u) => {
                let (domain, user) = match u.split_once(';') {
                    Some((d, u)) => (Some(non_empty(decode(d)?, "domaine vide")?), u),
                    None => (None, u),
                };
                (domain, Some(non_empty(decode(user)?, "utilisateur vide")?))
            }
        };

        let (host, port) = split_host_port(hostport)?;

        let mut parts = path.split('/').filter(|p| !p.is_empty());
        let share = parts.next().ok_or(invalid("partage manquant"))?;
        let share = component(decode(share)?, "partage invalide")?;
        let folder = parts
            .map(|p| component(decode(p)?, "dossier invalide"))
            .collect::<Result<_, _>>()?;

        Ok(Self {
            host,
            port,
            share,
            folder,
            domain,
            user,
        })
    }

    pub fn is_guest(&self) -> bool {
        self.user.is_none()
    }

    /// Path inside the share, `\`-separated, for a relative `/` path below the folder.
    pub(crate) fn remote_path<'a>(&self, rel: impl IntoIterator<Item = &'a str>) -> String {
        let mut path = self.folder.join("\\");
        for part in rel {
            if !path.is_empty() {
                path.push('\\');
            }
            path.push_str(part);
        }
        path
    }
}

/// Never shows the password: the location holds none.
impl fmt::Display for SmbLocation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "\\\\{}\\{}", self.host, self.share)?;
        for part in &self.folder {
            write!(f, "\\{part}")?;
        }
        Ok(())
    }
}

fn split_host_port(hostport: &str) -> Result<(String, u16), InvalidSmbLocation> {
    let (host, port) = if let Some(v6) = hostport.strip_prefix('[') {
        let (host, after) = v6
            .split_once(']')
            .ok_or(invalid("adresse IPv6 mal fermée"))?;
        match after {
            "" => (host, None),
            p => (
                host,
                Some(p.strip_prefix(':').ok_or(invalid("port invalide"))?),
            ),
        }
    } else {
        let (host, port) = match hostport.rsplit_once(':') {
            Some((h, p)) => (h, Some(p)),
            None => (hostport, None),
        };
        // An unbracketed IPv6 address would be split at its last `:` as a port.
        if host.contains(':') {
            return Err(invalid("adresse IPv6 sans crochets"));
        }
        (host, port)
    };
    if host.is_empty() || host.contains(['/', '\\', ' ', '%']) {
        return Err(invalid("hôte invalide"));
    }
    let port = match port {
        None => DEFAULT_PORT,
        Some(p) => p
            .parse::<u16>()
            .ok()
            .filter(|p| *p != 0)
            .ok_or(invalid("port invalide"))?,
    };
    Ok((host.to_owned(), port))
}

/// A share or folder name: one path component, never `.` or `..`.
fn component(name: String, reason: &'static str) -> Result<String, InvalidSmbLocation> {
    if name.is_empty() || name == "." || name == ".." || name.contains(['\\', '/', '\0']) {
        Err(invalid(reason))
    } else {
        Ok(name)
    }
}

fn non_empty(s: String, reason: &'static str) -> Result<String, InvalidSmbLocation> {
    if s.is_empty() {
        Err(invalid(reason))
    } else {
        Ok(s)
    }
}

/// Percent-decoding, so names with spaces or `@`/`;` can be written.
fn decode(s: &str) -> Result<String, InvalidSmbLocation> {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            // `from_str_radix` alone would accept a sign (`%+4`).
            let hex = bytes
                .get(i + 1..i + 3)
                .filter(|h| h.iter().all(u8::is_ascii_hexdigit))
                .and_then(|h| std::str::from_utf8(h).ok())
                .and_then(|h| u8::from_str_radix(h, 16).ok())
                .ok_or(invalid("encodage % invalide"))?;
            out.push(hex);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).map_err(|_| invalid("encodage % invalide"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_guest_share_root() {
        let l = SmbLocation::parse("smb://nas/public").unwrap();
        assert_eq!(l.host, "nas");
        assert_eq!(l.port, DEFAULT_PORT);
        assert_eq!(l.share, "public");
        assert!(l.folder.is_empty());
        assert!(l.is_guest());
        assert_eq!(l.remote_path([]), "");
        assert_eq!(l.remote_path(["a", "b.mkv"]), "a\\b.mkv");
    }

    #[test]
    fn parses_domain_user_port_and_folder() {
        let l = SmbLocation::parse("smb://WORK;bob@10.0.0.2:1445/Media/Films%20HD/").unwrap();
        assert_eq!(l.domain.as_deref(), Some("WORK"));
        assert_eq!(l.user.as_deref(), Some("bob"));
        assert_eq!(l.host, "10.0.0.2");
        assert_eq!(l.port, 1445);
        assert_eq!(l.share, "Media");
        assert_eq!(l.folder, ["Films HD"]);
        assert_eq!(l.remote_path(["x.mkv"]), "Films HD\\x.mkv");
        assert_eq!(l.to_string(), "\\\\10.0.0.2\\Media\\Films HD");
    }

    #[test]
    fn parses_ipv6_host() {
        let l = SmbLocation::parse("smb://[fd00::2]:4445/s").unwrap();
        assert_eq!(l.host, "fd00::2");
        assert_eq!(l.port, 4445);
    }

    #[test]
    fn rejects_malformed_locations() {
        for bad in [
            "",
            "nas/share",
            "smb://nas",
            "smb://nas/",
            "smb://bob:secret@nas/share",
            "smb://@nas/share",
            "smb://;bob@nas/share",
            "smb://nas:0/share",
            "smb://nas:99999/share",
            "smb://nas/share/../x",
            "smb://nas/share%2Fx",
            "smb://nas/share/a%zz",
            "smb://nas/share?x=1",
            "smb://[fd00::2/share",
            "smb://fd00::2/share",
            "smb://nas/%2E%2E",
            "smb://nas/..",
            "smb://nas/share/a%+1b",
        ] {
            assert!(SmbLocation::parse(bad).is_err(), "{bad:?}");
        }
    }
}
