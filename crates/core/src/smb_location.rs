//! `sources.location` for an SMB source:
//! `smb://[domain;]user@host[:port]/share[/folder…]`. Only non-secret fields
//! live here; the password is behind `credential_ref` (ADR-0010).
//!
//! Pure string handling, in core so `SourceService` can build a location from
//! the form fields and read it back to fill the edit form.

use std::fmt::{self, Write};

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

/// A form field of an SMB source, named like the `field` of an `AppError`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SmbField {
    Host,
    Port,
    Share,
    Folder,
    Domain,
    User,
}

impl SmbField {
    pub fn name(self) -> &'static str {
        match self {
            Self::Host => "host",
            Self::Port => "port",
            Self::Share => "share",
            Self::Folder => "folder",
            Self::Domain => "domain",
            Self::User => "user",
        }
    }
}

/// The SMB fields as typed in the form. Empty `port` means 445, empty `user`
/// means guest access.
#[derive(Debug, Clone, Copy, Default)]
pub struct SmbFields<'a> {
    pub host: &'a str,
    pub port: &'a str,
    pub share: &'a str,
    /// Folder inside the share, `/` or `\` separated.
    pub folder: &'a str,
    pub domain: &'a str,
    pub user: &'a str,
}

/// A form field the location cannot be built from: the message to show under
/// it and how to fix it, written where each check fails.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InvalidSmbField {
    pub field: SmbField,
    pub message: &'static str,
    pub suggestion: &'static str,
}

fn bad(field: SmbField, message: &'static str, suggestion: &'static str) -> InvalidSmbField {
    InvalidSmbField {
        field,
        message,
        suggestion,
    }
}

const HOST_HINT: &str =
    "Saisissez le nom ou l'adresse IP du serveur, par exemple nas.local ou 192.168.1.10.";
const SHARE_HINT: &str =
    "Saisissez le nom du partage seul, par exemple Media. Un sous-dossier va dans Dossier.";

/// User or domain: optional, free text apart from control characters.
fn optional_text(value: &str, field: SmbField) -> Result<Option<String>, InvalidSmbField> {
    let value = value.trim();
    if value.chars().any(char::is_control) {
        return Err(bad(
            field,
            "Caractère non autorisé.",
            "Retirez les caractères spéciaux.",
        ));
    }
    Ok((!value.is_empty()).then(|| value.to_owned()))
}

impl SmbLocation {
    /// Builds a location from the form fields, each checked on its own so the
    /// error can be shown under the right one. The result always survives
    /// `parse(to_url())`.
    pub fn from_fields(f: SmbFields<'_>) -> Result<Self, InvalidSmbField> {
        let host = f.host.trim();
        // `[fd00::2]` typed with its brackets is the same host.
        let host = host
            .strip_prefix('[')
            .and_then(|h| h.strip_suffix(']'))
            .unwrap_or(host);
        if host.is_empty() {
            return Err(bad(SmbField::Host, "Hôte manquant.", HOST_HINT));
        }
        // Never decoded by `parse`: anything that changes how the URL splits is refused.
        if host
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || "/\\%@?#;[]".contains(c))
        {
            return Err(bad(SmbField::Host, "Hôte invalide.", HOST_HINT));
        }
        // Only an IPv6 address may hold `:`; « nas:1445 » would read as one and
        // never resolve.
        if host.contains(':') && host.parse::<std::net::Ipv6Addr>().is_err() {
            return Err(bad(
                SmbField::Host,
                "Le port se saisit dans le champ Port.",
                "Saisissez l'hôte seul, par exemple nas.local, et le port dans le champ Port.",
            ));
        }

        let port = match f.port.trim() {
            "" => DEFAULT_PORT,
            p => parse_port(p).ok_or(bad(
                SmbField::Port,
                "Port invalide.",
                "Un nombre entre 1 et 65535. Laissez vide pour 445, le port SMB standard.",
            ))?,
        };

        let share = f.share.trim();
        if share.is_empty() {
            return Err(bad(SmbField::Share, "Partage manquant.", SHARE_HINT));
        }
        if share.contains(['/', '\\']) {
            return Err(bad(SmbField::Share, "Un seul nom de partage.", SHARE_HINT));
        }
        if !is_component(share) {
            return Err(bad(SmbField::Share, "Partage invalide.", SHARE_HINT));
        }

        let folder = f
            .folder
            .split(['/', '\\'])
            .map(str::trim)
            .filter(|p| !p.is_empty())
            .map(|p| {
                if is_component(p) {
                    Ok(p.to_owned())
                } else {
                    Err(bad(
                        SmbField::Folder,
                        "Dossier invalide.",
                        "Séparez les dossiers par /, sans « . » ni « .. ».",
                    ))
                }
            })
            .collect::<Result<Vec<_>, _>>()?;

        let user = optional_text(f.user, SmbField::User)?;
        let domain = optional_text(f.domain, SmbField::Domain)?;
        if domain.is_some() && user.is_none() {
            return Err(bad(
                SmbField::Domain,
                "Domaine sans utilisateur.",
                "Videz le domaine, ou saisissez aussi un utilisateur.",
            ));
        }

        Ok(Self {
            host: host.to_owned(),
            port,
            share: share.to_owned(),
            folder,
            domain,
            user,
        })
    }

    /// The `sources.location` value, percent-encoded so `parse` reads back
    /// exactly these fields.
    pub fn to_url(&self) -> String {
        let mut url = String::from("smb://");
        if let Some(user) = &self.user {
            if let Some(domain) = &self.domain {
                url.push_str(&encode(domain));
                url.push(';');
            }
            url.push_str(&encode(user));
            url.push('@');
        }
        if self.host.contains(':') {
            url.push('[');
            url.push_str(&self.host);
            url.push(']');
        } else {
            url.push_str(&self.host);
        }
        if self.port != DEFAULT_PORT {
            let _ = write!(url, ":{}", self.port);
        }
        for part in std::iter::once(&self.share).chain(&self.folder) {
            url.push('/');
            url.push_str(&encode(part));
        }
        url
    }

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

    /// Whether both log on to the same server with the same account. Host,
    /// domain and user names are case-insensitive in SMB.
    pub fn same_logon(&self, other: &Self) -> bool {
        fn same(a: &Option<String>, b: &Option<String>) -> bool {
            match (a, b) {
                (Some(a), Some(b)) => a.eq_ignore_ascii_case(b),
                (a, b) => a.is_none() && b.is_none(),
            }
        }
        self.host.eq_ignore_ascii_case(&other.host)
            && self.port == other.port
            && same(&self.domain, &other.domain)
            && same(&self.user, &other.user)
    }

    /// Path inside the share, `\`-separated, for a relative `/` path below the folder.
    pub fn remote_path<'a>(&self, rel: impl IntoIterator<Item = &'a str>) -> String {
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
        Some(p) => parse_port(p).ok_or(invalid("port invalide"))?,
    };
    Ok((host.to_owned(), port))
}

fn parse_port(p: &str) -> Option<u16> {
    p.parse::<u16>().ok().filter(|p| *p != 0)
}

/// A share or folder name: one path component, never `.` or `..`.
fn is_component(name: &str) -> bool {
    !matches!(name, "" | "." | "..") && !name.contains(['\\', '/', '\0'])
}

fn component(name: String, reason: &'static str) -> Result<String, InvalidSmbLocation> {
    if is_component(&name) {
        Ok(name)
    } else {
        Err(invalid(reason))
    }
}

fn non_empty(s: String, reason: &'static str) -> Result<String, InvalidSmbLocation> {
    if s.is_empty() {
        Err(invalid(reason))
    } else {
        Ok(s)
    }
}

/// Percent-encoding of everything outside the URL unreserved and sub-delim
/// characters that `parse` does not split on.
fn encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~!$&'()*+,=".contains(&b) {
            out.push(char::from(b));
        } else {
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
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

    fn fields<'a>(host: &'a str, share: &'a str) -> SmbFields<'a> {
        SmbFields {
            host,
            share,
            ..SmbFields::default()
        }
    }

    #[test]
    fn fields_roundtrip_through_the_url() {
        let cases = [
            fields("nas", "public"),
            SmbFields {
                port: " 1445 ",
                folder: "/Films HD\\2024/",
                domain: "WORK",
                user: "bob@home;x",
                ..fields(" 10.0.0.2 ", "Média 100%")
            },
            SmbFields {
                port: "445",
                user: "alice",
                ..fields("[fd00::2]", "s")
            },
        ];
        for f in cases {
            let built = SmbLocation::from_fields(f).unwrap();
            let url = built.to_url();
            assert_eq!(SmbLocation::parse(&url), Ok(built.clone()), "{url}");
        }
        let l = SmbLocation::from_fields(SmbFields {
            folder: "a/ b /",
            ..fields("nas", "s")
        })
        .unwrap();
        assert_eq!(l.folder, ["a", "b"]);
        assert_eq!(l.to_url(), "smb://nas/s/a/b");
        assert!(l.is_guest());
    }

    #[test]
    fn each_bad_field_is_named() {
        use SmbField::*;
        let cases = [
            (fields("", "s"), Host),
            (fields("my nas", "s"), Host),
            (fields("bob@nas", "s"), Host),
            (fields("nas/x", "s"), Host),
            (fields("nas.local:1445", "s"), Host),
            (fields("192.168.1.10:445", "s"), Host),
            (fields("[nas:1]", "s"), Host),
            (
                SmbFields {
                    port: "abc",
                    ..fields("nas", "s")
                },
                Port,
            ),
            (
                SmbFields {
                    port: "0",
                    ..fields("nas", "s")
                },
                Port,
            ),
            (
                SmbFields {
                    port: "70000",
                    ..fields("nas", "s")
                },
                Port,
            ),
            (fields("nas", " "), Share),
            (fields("nas", "a/b"), Share),
            (fields("nas", ".."), Share),
            (
                SmbFields {
                    folder: "a/../b",
                    ..fields("nas", "s")
                },
                Folder,
            ),
            (
                SmbFields {
                    domain: "WORK",
                    ..fields("nas", "s")
                },
                Domain,
            ),
            (
                SmbFields {
                    user: "bo\u{7}b",
                    ..fields("nas", "s")
                },
                User,
            ),
        ];
        for (f, field) in cases {
            assert_eq!(
                SmbLocation::from_fields(f).map_err(|e| e.field),
                Err(field),
                "{f:?}"
            );
        }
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
