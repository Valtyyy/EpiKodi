//! `SmbConnector` over the `smb` crate (ADR-004), using the calls validated by
//! docs/spikes/2.3-smb.md. Deadlines are applied by the provider: the crate
//! does not bound `share_connect` on a frozen host.

use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use futures_util::StreamExt;
use futures_util::stream;
use smb::connection::EncryptionMode;
use smb::{
    Client, ClientConfig, ConnectionConfig, Directory, File, FileAccessMask, FileCreateArgs,
    GetLen, ReadAt, Resource, UncPath,
};
use smb_fscc::{DirAccessMask, FileDirectoryInformation};
use tokio::sync::mpsc;

use super::client_port::{
    DirItem, DirStream, SmbAuth, SmbConnector, SmbFailure, SmbFile, SmbShare,
};
use super::location::SmbLocation;
use super::{CLOSE_DEADLINE, DEADLINE};

/// Items buffered between the listing task and the provider.
const LIST_CHANNEL: usize = 128;

pub(crate) struct SmbCrateConnector;

#[async_trait]
impl SmbConnector for SmbCrateConnector {
    async fn connect(
        &self,
        location: &SmbLocation,
        auth: &SmbAuth,
    ) -> Result<Arc<dyn SmbShare>, SmbFailure> {
        let mut connection = ConnectionConfig {
            port: Some(location.port),
            // Bounds requests in flight; the connection itself is bounded by the caller.
            timeout: Some(DEADLINE),
            encryption_mode: EncryptionMode::Allowed,
            allow_unsigned_guest_access: auth.guest,
            ..Default::default()
        };
        connection.auth_methods.kerberos = false;
        connection.auth_methods.ntlm = true;
        let client = Client::new(ClientConfig {
            connection,
            ..Default::default()
        });
        let root = UncPath::new(&location.host)
            .and_then(|p| p.with_share(&location.share))
            .map_err(|e| SmbFailure::Other(e.to_string()))?;
        client
            .share_connect(&root, &auth.user, auth.password.expose().to_owned())
            .await
            .map_err(classify)?;
        Ok(Arc::new(CrateShare { client, root }))
    }
}

struct CrateShare {
    client: Client,
    root: UncPath,
}

impl CrateShare {
    async fn open(&self, path: &str, args: &FileCreateArgs) -> Result<Resource, SmbFailure> {
        let target = if path.is_empty() {
            self.root.clone().with_no_path()
        } else {
            self.root.clone().with_path(path)
        };
        self.client
            .create_file(&target, args)
            .await
            .map_err(classify)
    }
}

#[async_trait]
impl SmbShare for CrateShare {
    async fn list_dir(&self, path: &str) -> Result<DirStream, SmbFailure> {
        let args = FileCreateArgs::make_open_existing(
            DirAccessMask::new()
                .with_list_directory(true)
                .with_synchronize(true)
                .into(),
        );
        let dir = match self.open(path, &args).await? {
            Resource::Directory(d) => Arc::new(d),
            _ => return Err(SmbFailure::NotFound),
        };
        // The query stream borrows the handle: a task owns both and forwards
        // items. It stops when the receiver is dropped, then closes the handle.
        let (tx, rx) = mpsc::channel(LIST_CHANNEL);
        tokio::spawn(async move {
            match Directory::query::<FileDirectoryInformation>(&dir, "*").await {
                Err(e) => {
                    let _ = tx.send(Err(classify(e))).await;
                }
                Ok(mut items) => {
                    while let Some(item) = items.next().await {
                        let item = match item {
                            Ok(info) => match dir_item(info) {
                                Some(item) => Ok(item),
                                None => continue,
                            },
                            Err(e) => Err(classify(e)),
                        };
                        let failed = item.is_err();
                        if tx.send(item).await.is_err() || failed {
                            break;
                        }
                    }
                }
            }
            let _ = tokio::time::timeout(CLOSE_DEADLINE, dir.close()).await;
        });
        Ok(stream::unfold(rx, |mut rx| async move { rx.recv().await.map(|i| (i, rx)) }).boxed())
    }

    async fn open_file(&self, path: &str) -> Result<Arc<dyn SmbFile>, SmbFailure> {
        let args =
            FileCreateArgs::make_open_existing(FileAccessMask::new().with_generic_read(true));
        match self.open(path, &args).await? {
            Resource::File(file) => {
                // Known since the open response: no round trip.
                let len = file.get_len().await.map_err(classify)?;
                Ok(Arc::new(CrateFile { file, len }))
            }
            _ => Err(SmbFailure::NotFound),
        }
    }

    async fn close(&self) {
        let _ = self.client.close().await;
    }
}

struct CrateFile {
    file: File,
    len: u64,
}

#[async_trait]
impl SmbFile for CrateFile {
    fn len(&self) -> u64 {
        self.len
    }

    async fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<usize, SmbFailure> {
        self.file.read_at(buf, offset).await.map_err(classify)
    }

    async fn close(&self) {
        let _ = self.file.close().await;
    }
}

fn dir_item(info: FileDirectoryInformation) -> Option<DirItem> {
    let name = String::try_from(info.file_name).ok();
    if matches!(name.as_deref(), Some("." | "..")) {
        return None;
    }
    let modified = SystemTime::from(info.last_write_time);
    Some(DirItem {
        name,
        is_dir: info.file_attributes.directory(),
        is_reparse: info.file_attributes.reparse_point(),
        size: info.end_of_file,
        modified_ms: modified
            .duration_since(UNIX_EPOCH)
            .unwrap_or(Duration::ZERO)
            .as_millis()
            .try_into()
            .unwrap_or(u64::MAX),
    })
}

/// NTSTATUS values that decide how a failure is handled (MS-ERREF 2.3.1).
mod status {
    pub const ACCESS_DENIED: u32 = 0xC000_0022;
    pub const OBJECT_NAME_INVALID: u32 = 0xC000_0033;
    pub const OBJECT_NAME_NOT_FOUND: u32 = 0xC000_0034;
    pub const OBJECT_PATH_NOT_FOUND: u32 = 0xC000_003A;
    pub const LOGON_FAILURE: u32 = 0xC000_006D;
    pub const ACCOUNT_RESTRICTION: u32 = 0xC000_006E;
    pub const PASSWORD_EXPIRED: u32 = 0xC000_0071;
    pub const ACCOUNT_DISABLED: u32 = 0xC000_0072;
    pub const FILE_IS_A_DIRECTORY: u32 = 0xC000_00BA;
    pub const BAD_NETWORK_NAME: u32 = 0xC000_00CC;
    pub const NOT_A_DIRECTORY: u32 = 0xC000_0103;
    pub const USER_SESSION_DELETED: u32 = 0xC000_0203;
    pub const CONNECTION_DISCONNECTED: u32 = 0xC000_020C;
    pub const ACCOUNT_LOCKED_OUT: u32 = 0xC000_0234;
    pub const NETWORK_SESSION_EXPIRED: u32 = 0xC000_035C;
}

fn classify(e: smb::Error) -> SmbFailure {
    use smb::Error as E;
    match &e {
        E::UnexpectedMessageStatus(code) | E::ReceivedErrorMessage(code, _) => {
            from_status(*code, &e)
        }
        // Errors seen on a stopped, paused or restarted server (spike 2.3 §3).
        // `IoError` also wraps every read failure as text: treated as fatal.
        E::ConnectionStopped
        | E::TransportError(_)
        | E::OperationTimeout(..)
        | E::MessageProcessingError(_)
        | E::IoError(_)
        | E::Cancelled(_)
        | E::JoinError(_)
        | E::AcquireError(_)
        | E::LockError => SmbFailure::Network(e.to_string()),
        _ => SmbFailure::Other(e.to_string()),
    }
}

fn from_status(code: u32, e: &smb::Error) -> SmbFailure {
    use status::*;
    match code {
        LOGON_FAILURE | ACCOUNT_RESTRICTION | PASSWORD_EXPIRED | ACCOUNT_DISABLED
        | ACCOUNT_LOCKED_OUT => SmbFailure::Auth,
        ACCESS_DENIED => SmbFailure::Denied,
        OBJECT_NAME_INVALID
        | OBJECT_NAME_NOT_FOUND
        | OBJECT_PATH_NOT_FOUND
        | FILE_IS_A_DIRECTORY
        | NOT_A_DIRECTORY => SmbFailure::NotFound,
        BAD_NETWORK_NAME => SmbFailure::NoShare,
        USER_SESSION_DELETED | CONNECTION_DISCONNECTED | NETWORK_SESSION_EXPIRED => {
            SmbFailure::Network(e.to_string())
        }
        _ => SmbFailure::Other(e.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn statuses_seen_in_the_spike_are_classified() {
        let s = |code| classify(smb::Error::UnexpectedMessageStatus(code));
        assert_eq!(s(0xc000006d), SmbFailure::Auth);
        assert_eq!(s(0xc0000022), SmbFailure::Denied);
        assert_eq!(s(0xc00000cc), SmbFailure::NoShare);
        assert_eq!(s(0xc0000034), SmbFailure::NotFound);
        assert!(s(0xc000020c).poisons_client());
    }

    #[test]
    fn connection_errors_poison_the_client() {
        for e in [
            smb::Error::ConnectionStopped,
            smb::Error::MessageProcessingError("Failed to send message to worker!".into()),
            smb::Error::IoError(std::io::ErrorKind::ConnectionRefused.into()),
        ] {
            assert!(matches!(classify(e), SmbFailure::Network(_)));
        }
    }
}
