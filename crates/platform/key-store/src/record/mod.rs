//! Record encoding: `TAUK` magic, format version, kind tag, then the payload.
use crate::prelude::*;

use crypto::NoiseKeyPair;
use zeroize::Zeroizing;

use crate::secret::MAX_PROVIDER_SECRET_LEN;

const MAGIC: &[u8; 4] = b"TAUK";
pub(crate) const FORMAT_VERSION: u8 = 1;
const HEADER_LEN: usize = 6;
const KEY_LEN: usize = 32;
/// Upper bound on any stored record; reads beyond it are rejected unparsed.
pub(crate) const MAX_RECORD_LEN: usize = HEADER_LEN + MAX_PROVIDER_SECRET_LEN;

pub(crate) type RecordBytes = Zeroizing<Vec<u8>>;

const fn tag(kind: SecretKind) -> u8 {
    match kind {
        SecretKind::MasterIdentity => 1,
        SecretKind::DeviceCredential => 2,
        SecretKind::ProviderKey => 3,
    }
}

fn start(kind: SecretKind, payload_len: usize) -> RecordBytes {
    let mut bytes = Zeroizing::new(Vec::with_capacity(HEADER_LEN + payload_len));
    bytes.extend_from_slice(MAGIC);
    bytes.push(FORMAT_VERSION);
    bytes.push(tag(kind));
    bytes
}

pub(crate) fn encode_identity(identity: &NoiseKeyPair) -> RecordBytes {
    let mut bytes = start(SecretKind::MasterIdentity, 2 * KEY_LEN);
    bytes.extend_from_slice(identity.private_key());
    bytes.extend_from_slice(identity.public_key().as_bytes());
    bytes
}

pub(crate) fn encode_credential(credential: &DeviceCredential) -> RecordBytes {
    let mut bytes = start(SecretKind::DeviceCredential, 3 * KEY_LEN);
    bytes.extend_from_slice(credential.device_keypair().private_key());
    bytes.extend_from_slice(credential.device_keypair().public_key().as_bytes());
    bytes.extend_from_slice(credential.master_static_key());
    bytes
}

pub(crate) fn encode_provider(secret: &WriteOnlySecret) -> RecordBytes {
    let mut bytes = start(SecretKind::ProviderKey, secret.as_bytes().len());
    bytes.extend_from_slice(secret.as_bytes());
    bytes
}

fn payload(bytes: &[u8], kind: SecretKind) -> Result<&[u8], Error> {
    if bytes.len() > MAX_RECORD_LEN {
        return Err(key_store_err!(
            InvalidData,
            "key-store record exceeds the size limit"
        ));
    }
    let header = bytes.get(..HEADER_LEN);
    let expected = [
        MAGIC[0],
        MAGIC[1],
        MAGIC[2],
        MAGIC[3],
        FORMAT_VERSION,
        tag(kind),
    ];
    if header != Some(expected.as_slice()) {
        return Err(key_store_err!(
            InvalidData,
            "key-store record has an invalid header"
        ));
    }
    Ok(bytes.get(HEADER_LEN..).unwrap_or_default())
}

fn split_keys<const N: usize>(payload: &[u8]) -> Result<[&[u8]; N], Error> {
    if payload.len() != N * KEY_LEN {
        return Err(key_store_err!(
            InvalidData,
            "key-store record has an invalid length"
        ));
    }
    let mut keys = [&[][..]; N];
    for (slot, chunk) in keys.iter_mut().zip(payload.as_chunks::<KEY_LEN>().0) {
        *slot = chunk.as_slice();
    }
    Ok(keys)
}

fn keypair(private: &[u8], public: &[u8]) -> Result<NoiseKeyPair, Error> {
    NoiseKeyPair::new(private.to_vec(), public.to_vec())
        .map_err(|error| key_store_err!(Crypto, "stored keypair is inconsistent", error))
}

pub(crate) fn decode_identity(bytes: &[u8]) -> Result<NoiseKeyPair, Error> {
    let [private, public] = split_keys::<2>(payload(bytes, SecretKind::MasterIdentity)?)?;
    keypair(private, public)
}

pub(crate) fn decode_credential(bytes: &[u8]) -> Result<DeviceCredential, Error> {
    let [private, public, master] = split_keys::<3>(payload(bytes, SecretKind::DeviceCredential)?)?;
    let device = keypair(private, public)?;
    let master: [u8; KEY_LEN] = master
        .try_into()
        .map_err(|error| key_store_err!(InvalidData, "invalid pinned master key", error))?;
    Ok(DeviceCredential::new(device, master))
}

pub(crate) fn decode_provider(bytes: &[u8]) -> Result<ProviderSecret, Error> {
    let secret = payload(bytes, SecretKind::ProviderKey)?;
    ProviderSecret::from_stored(Zeroizing::new(secret.to_vec()))
}

#[cfg(feature = "fuzzing")]
pub(crate) fn fuzz_parse(bytes: &[u8]) {
    let _identity = decode_identity(bytes);
    let _credential = decode_credential(bytes);
    let _provider = decode_provider(bytes);
}
