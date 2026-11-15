use crate::prelude::*;

use crypto::NoiseKeyPair;

use crate::record::{self, RecordBytes};

pub(crate) use sealed::WriteMode;

pub(crate) mod sealed {
    use super::{Error, KeyAlias, RecordBytes};

    /// How a raw record write treats an existing record.
    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    pub enum WriteMode {
        Replace,
        CreateNew,
    }

    /// Raw record access. Unnameable outside the crate, which seals [`super::KeyStore`].
    pub trait Backend {
        fn read_record(&self, alias: &KeyAlias) -> Result<RecordBytes, Error>;
        fn write_record(
            &self,
            alias: &KeyAlias,
            bytes: &[u8],
            mode: WriteMode,
        ) -> Result<(), Error>;
        fn delete_record(&self, alias: &KeyAlias) -> Result<(), Error>;
        /// Every stored alias; records whose name is no alias are skipped.
        fn list_records(&self) -> Result<Vec<KeyAlias>, Error>;
    }
}

/// Alias-addressed secret storage.
///
/// **Design:** sealed (only [`FileKeyStore`] and [`OsKeyStore`] implement it,
/// so record encoding and zeroization stay in this crate) and object-safe, for
/// use as `Arc<dyn KeyStore>`.
///
/// **Blocking:** every method performs synchronous filesystem or OS
/// secret-service I/O on the caller's thread and may block (an OS store can
/// wait on an unlock prompt). Async callers run these calls on a blocking pool
/// and own the deadline; no method observes cancellation, and dropping a
/// waiting caller does not abort the underlying operation.
///
/// **Atomicity:** a write publishes one complete record or leaves the previous
/// record in place. Each method checks that the alias names the method's
/// [`SecretKind`] before any I/O.
///
/// Provider keys are put-only from the client's side: [`WriteOnlySecret`] has
/// no accessor, and only the master reads them back via
/// [`KeyStore::get_provider_key`] to call providers.
pub trait KeyStore: sealed::Backend + Send + Sync + std::fmt::Debug {
    /// Loads the master Noise identity stored under `alias`.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidAlias`] when `alias` is not an identity alias,
    /// [`ErrorKind::NotFound`] when absent, [`ErrorKind::InvalidData`] for a
    /// malformed record, [`ErrorKind::Crypto`] for an inconsistent keypair,
    /// [`ErrorKind::InsecurePermissions`] for an exposed file backend, and
    /// [`ErrorKind::Io`], [`ErrorKind::Unavailable`], [`ErrorKind::Locked`] or
    /// [`ErrorKind::AccessDenied`] for storage failures. Reads never mutate.
    ///
    /// # Panics
    ///
    /// Never panics.
    fn get_identity(&self, alias: &KeyAlias) -> Result<NoiseKeyPair, Error> {
        alias.expect_kind(SecretKind::MasterIdentity)?;
        record::decode_identity(&self.read_record(alias)?)
    }

    /// Stores (or atomically replaces) the identity under `alias`.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidAlias`] for a non-identity alias, plus the storage
    /// errors listed on [`KeyStore::get_identity`]. On error the previous
    /// record, if any, is unchanged.
    ///
    /// # Panics
    ///
    /// Never panics.
    fn put_identity(&self, alias: &KeyAlias, identity: &NoiseKeyPair) -> Result<(), Error> {
        alias.expect_kind(SecretKind::MasterIdentity)?;
        self.write_record(
            alias,
            &record::encode_identity(identity),
            WriteMode::Replace,
        )
    }

    /// Loads the identity under `alias`, or generates and stores one.
    ///
    /// Creation never overwrites: if another writer publishes first, its
    /// identity is loaded and returned instead.
    ///
    /// # Errors
    ///
    /// As [`KeyStore::get_identity`] and [`KeyStore::put_identity`], plus
    /// [`ErrorKind::Crypto`] when key generation fails.
    ///
    /// # Panics
    ///
    /// Never panics.
    fn get_or_create_identity(&self, alias: &KeyAlias) -> Result<NoiseKeyPair, Error> {
        match self.get_identity(alias) {
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            other => return other,
        }
        let identity = crypto::generate_noise_keypair()
            .map_err(|error| key_store_err!(Crypto, "failed to generate an identity", error))?;
        match self.write_record(
            alias,
            &record::encode_identity(&identity),
            WriteMode::CreateNew,
        ) {
            Ok(()) => Ok(identity),
            Err(error) if error.kind() == ErrorKind::AlreadyExists => self.get_identity(alias),
            Err(error) => Err(error),
        }
    }

    /// Loads the device credential for one master.
    ///
    /// # Errors
    ///
    /// As [`KeyStore::get_identity`], for a device-credential alias.
    ///
    /// # Panics
    ///
    /// Never panics.
    fn get_device_credential(&self, alias: &KeyAlias) -> Result<DeviceCredential, Error> {
        alias.expect_kind(SecretKind::DeviceCredential)?;
        record::decode_credential(&self.read_record(alias)?)
    }

    /// Stores (or atomically replaces) the device credential for one master.
    ///
    /// # Errors
    ///
    /// As [`KeyStore::put_identity`], for a device-credential alias.
    ///
    /// # Panics
    ///
    /// Never panics.
    fn put_device_credential(
        &self,
        alias: &KeyAlias,
        credential: &DeviceCredential,
    ) -> Result<(), Error> {
        alias.expect_kind(SecretKind::DeviceCredential)?;
        self.write_record(
            alias,
            &record::encode_credential(credential),
            WriteMode::Replace,
        )
    }

    /// Reads a provider key back; master-side only, for provider calls.
    ///
    /// # Errors
    ///
    /// As [`KeyStore::get_identity`], for a provider alias.
    ///
    /// # Panics
    ///
    /// Never panics.
    fn get_provider_key(&self, alias: &KeyAlias) -> Result<ProviderSecret, Error> {
        alias.expect_kind(SecretKind::ProviderKey)?;
        record::decode_provider(&self.read_record(alias)?)
    }

    /// Stores (or atomically replaces) a provider key. The secret is consumed
    /// and zeroized.
    ///
    /// # Errors
    ///
    /// As [`KeyStore::put_identity`], for a provider alias.
    ///
    /// # Panics
    ///
    /// Never panics.
    fn put_provider_key(&self, alias: &KeyAlias, secret: WriteOnlySecret) -> Result<(), Error> {
        alias.expect_kind(SecretKind::ProviderKey)?;
        self.write_record(alias, &record::encode_provider(&secret), WriteMode::Replace)
    }

    /// Stores a provider key only when `alias` is unused; never overwrites.
    ///
    /// # Errors
    ///
    /// As [`KeyStore::put_provider_key`], with [`ErrorKind::AlreadyExists`] when
    /// the candidate alias has already been published.
    fn put_provider_key_if_absent(
        &self,
        alias: &KeyAlias,
        secret: WriteOnlySecret,
    ) -> Result<(), Error> {
        alias.expect_kind(SecretKind::ProviderKey)?;
        self.write_record(
            alias,
            &record::encode_provider(&secret),
            WriteMode::CreateNew,
        )
    }

    /// Deletes the record under `alias`, whatever its kind.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::NotFound`] when absent (callers reconciling may ignore
    /// it), plus the storage errors listed on [`KeyStore::get_identity`].
    ///
    /// # Panics
    ///
    /// Never panics.
    fn delete(&self, alias: &KeyAlias) -> Result<(), Error> {
        self.delete_record(alias)
    }

    /// Lists the stored aliases of `kind`, sorted, so a reconcile can delete orphans.
    /// Only alias names are read, never secret material. Stored names that are not a
    /// valid alias of this store (temporaries, foreign files or accounts) are skipped.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InsecurePermissions`] for an exposed file backend, and
    /// [`ErrorKind::Io`], [`ErrorKind::Unavailable`], [`ErrorKind::Locked`] or
    /// [`ErrorKind::AccessDenied`] for storage failures. Listing never mutates.
    ///
    /// # Panics
    ///
    /// Never panics.
    fn list(&self, kind: SecretKind) -> Result<Vec<KeyAlias>, Error> {
        let mut aliases: Vec<KeyAlias> = self
            .list_records()?
            .into_iter()
            .filter(|alias| alias.kind() == kind)
            .collect();
        aliases.sort_by(|left, right| left.as_str().cmp(right.as_str()));
        aliases.dedup();
        Ok(aliases)
    }
}
