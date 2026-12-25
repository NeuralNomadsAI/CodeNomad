//! The certificates the HTTPS listener presents: the supplied ones, or what this server issues in
//! the private `tls/` folder, keeps and makes again.
//!
//! Paired applications recognise a generated leaf or its public key and ignore its date, so both
//! keys are kept whenever a certificate is made again: deleting `server-key.pem` is how a person
//! replaces the server's key.
use rcgen::{
    BasicConstraints, CertificateParams, DnType, DnValue, ExtendedKeyUsagePurpose, IsCa, Issuer, KeyPair,
    KeyUsagePurpose, PublicKeyData,
};
use rustls_pki_types::{CertificateDer, pem::PemObject};
use sha2::{Digest, Sha256};
use std::{fs, io, net::IpAddr, path::Path};

use super::tls::{Failure, Settings};
use crate::fs_util::private_io::{private_directory, write_private};

/// Apple platforms require 825 days or fewer of "all TLS server certificates":
/// <https://support.apple.com/en-us/103769>.
const LEAF_DAYS: i64 = 820;
const AUTHORITY_DAYS: i64 = 3650;
/// A certificate closer than this to its end is made again.
const MARGIN_DAYS: i64 = 3;
const AUTHORITY_NAME: &str = "CodeNomad Local CA";

pub(super) struct Material {
    pub key: String,
    /// The leaf and its authority.
    pub chain: String,
    /// The generated chain applications are paired with: the first leaf of the server's key.
    /// `None` for supplied certificates.
    pub paired: Option<String>,
}

fn chain(leaf: &str, authority: &str) -> String {
    format!("{}\n{authority}", leaf.trim_end())
}

pub(super) fn leaf(pem: &str) -> Result<CertificateDer<'static>, Failure> {
    Ok(CertificateDer::pem_slice_iter(pem.as_bytes()).next().transpose()?.ok_or("Certificate missing")?)
}

fn key_in(pem: &str) -> Option<String> {
    codenomad_tls_pin::key_of(&leaf(pem).ok()?)
}

fn key_id(key: &KeyPair) -> String {
    format!("{:x}", Sha256::digest(key.subject_public_key_info()))
}

pub(super) fn fresh(pem: &str, days: i64, names: &[String]) -> bool {
    use x509_parser::prelude::*;
    let Ok(der) = leaf(pem) else { return false };
    let Ok((_, cert)) = parse_x509_certificate(&der) else { return false };
    cert.validity().is_valid()
        && cert.validity().not_after.timestamp() > ::time::OffsetDateTime::now_utc().unix_timestamp() + days * 86400
        && cert.raw_serial().first().is_some_and(|b| b & 0x80 == 0)
        && cert.raw_serial().iter().any(|b| *b != 0)
        && (names.is_empty()
            || cert.subject_alternative_name().ok().flatten().is_some_and(|san| {
                names.iter().all(|name| {
                    san.value.general_names.iter().any(|entry| match entry {
                        GeneralName::DNSName(s) => s.eq_ignore_ascii_case(name),
                        GeneralName::IPAddress(bytes) => match name.parse::<IpAddr>() {
                            Ok(IpAddr::V4(ip)) => *bytes == ip.octets(),
                            Ok(IpAddr::V6(ip)) => *bytes == ip.octets(),
                            _ => false,
                        },
                        _ => false,
                    })
                })
            }))
}

fn params(names: Vec<String>, cn: &str, days: i64) -> Result<CertificateParams, Failure> {
    let mut params = CertificateParams::new(names)?;
    let now = time::OffsetDateTime::now_utc();
    params.not_before = now - time::Duration::minutes(1);
    params.not_after = now + time::Duration::days(days);
    params.distinguished_name.push(DnType::CommonName, cn);
    // `rcgen` derives the serial from the key, which is kept: Firefox refuses two certificates of
    // one issuer that share a serial.
    let mut serial = uuid::Uuid::new_v4().into_bytes();
    serial[0] &= 0x7f;
    params.serial_number = Some(serial.to_vec().into());
    Ok(params)
}

/// Some authorities of this folder spell their name as a `PrintableString`: a browser holding one
/// matches the name byte for byte, so its successor spells it alike.
fn printable_name(pem: &str) -> bool {
    use x509_parser::{der_parser::asn1_rs::Tag, parse_x509_certificate};
    let Ok(der) = leaf(pem) else { return false };
    let Ok((_, cert)) = parse_x509_certificate(&der) else { return false };
    cert.subject().iter_common_name().next().is_some_and(|name| name.attr_value().tag() == Tag::PrintableString)
}

fn authority(key: &KeyPair, former: &str) -> Result<String, Failure> {
    let mut p = params(vec![], AUTHORITY_NAME, AUTHORITY_DAYS)?;
    if printable_name(former) {
        p.distinguished_name.push(DnType::CommonName, DnValue::PrintableString(AUTHORITY_NAME.try_into()?));
    }
    p.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    p.key_usages = vec![KeyUsagePurpose::KeyCertSign, KeyUsagePurpose::CrlSign, KeyUsagePurpose::DigitalSignature];
    Ok(p.self_signed(key)?.pem())
}

/// The key saved at `path`, or a new one saved there when the file is absent or holds none. The
/// flag says the key is new.
fn kept_key(path: &Path) -> Result<(KeyPair, bool), Failure> {
    match fs::read(path) {
        Ok(bytes) => {
            if let Some(key) = std::str::from_utf8(&bytes).ok().and_then(|pem| KeyPair::from_pem(pem).ok()) {
                return Ok((key, false));
            }
            // A new key is the only way to start; applications paired with the former one are cut.
            let warning = format!("TLS: {} holds no readable private key and is replaced", path.display());
            // The desktop application drops the server's stderr; `--log-destination stdout` has no log file.
            eprintln!("{warning}");
            crate::host::log_file::warn("app", &warning);
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    let key = rsa()?;
    write_private(path, pkcs1_pem(&key)?.as_bytes())?;
    Ok((key, true))
}

/// The certificate saved at `path`; `None` when the file is absent or is no text, so it is made
/// again. Another read error stops the start: the first leaf has no other copy.
fn saved(path: &Path) -> Result<Option<String>, Failure> {
    match fs::read(path) {
        Ok(bytes) => Ok(String::from_utf8(bytes).ok()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

pub(super) fn material(s: &Settings) -> Result<Material, Failure> {
    let (dir, host) = (s.dir.as_path(), s.name.as_str());
    let [key, cert, ca] = s.files.clone();
    if key.is_some() || cert.is_some() || ca.is_some() {
        let cert = fs::read_to_string(cert.ok_or("TLS certificate missing")?)?;
        let issuers = ca.map(fs::read_to_string).transpose()?.unwrap_or_default();
        return Ok(Material {
            key: fs::read_to_string(key.ok_or("TLS key missing")?)?,
            chain: chain(&cert, &issuers),
            paired: None,
        });
    }
    private_directory(dir)?;
    let mut names = vec!["localhost".into(), "127.0.0.1".into()];
    if s.bind.ip.is_unspecified() {
        names.push(if s.bind.ip.is_ipv6() { "::1".into() } else { "0.0.0.0".into() });
    } else {
        names.push(host.trim_matches(['[', ']']).into());
    }
    names.extend(
        s.sans
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.trim_matches(['[', ']']).split('%').next().unwrap_or(s).to_ascii_lowercase()),
    );
    names.sort();
    names.dedup();
    // The folder is shared with the reference (`server/tls.ts`), whose `node-forge` reads RSA keys only:
    // its authority key is reused as is, and what this server issues is what the reference issues.
    let (ca_path, ca_key_path) = (dir.join("ca-cert.pem"), dir.join("ca-key.pem"));
    let (leaf_path, key_path) = (dir.join("server-cert.pem"), dir.join("server-key.pem"));
    let first_path = dir.join("server-cert-first.pem");
    let (ca_key, new_authority) = kept_key(&ca_key_path)?;
    let (key, _) = kept_key(&key_path)?;
    let server_key = Some(key_id(&key));
    let mut certificate = saved(&leaf_path)?.unwrap_or_default();
    let mut ca = fs::read_to_string(&ca_path).unwrap_or_default();
    // Nothing is written while the leaf and its authority are good: the folder may be read-only.
    let renew = new_authority
        || !fresh(&ca, 0, &[])
        || !fresh(&certificate, MARGIN_DAYS, &names)
        || key_in(&certificate) != server_key;

    // The authority outlives what it signs, and is the one of the saved key.
    if renew && (!fresh(&ca, LEAF_DAYS, &[]) || key_in(&ca) != Some(key_id(&ca_key))) {
        ca = authority(&ca_key, &ca)?;
        write_private(&ca_path, ca.as_bytes())?;
    }

    let mut first = saved(&first_path)?.filter(|pem| key_in(pem) == server_key);
    if renew {
        // Applications older than key recognition know the first leaf only: kept before it goes.
        if first.is_none() && key_in(&certificate) == server_key {
            write_private(&first_path, certificate.as_bytes())?;
            first = Some(certificate);
        }
        let issuer = Issuer::from_ca_cert_pem(&ca, ca_key)?;
        let cn = if host == "127.0.0.1" || s.bind.ip.is_unspecified() { "localhost" } else { host };
        let mut p = params(names, cn, LEAF_DAYS)?;
        p.is_ca = IsCa::ExplicitNoCa;
        p.key_usages = vec![KeyUsagePurpose::DigitalSignature, KeyUsagePurpose::KeyEncipherment];
        p.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
        certificate = p.signed_by(&key, &issuer)?.pem();
        write_private(&leaf_path, certificate.as_bytes())?;
    }
    Ok(Material {
        key: fs::read_to_string(key_path)?,
        chain: chain(&certificate, &ca),
        paired: Some(chain(first.as_deref().unwrap_or(&certificate), &ca)),
    })
}

/// RSA-2048 signing with SHA-256, as `forge.pki.rsa.generateKeyPair(2048)` and `md.sha256`.
fn rsa() -> Result<KeyPair, Failure> {
    Ok(KeyPair::generate_rsa_for(&rcgen::PKCS_RSA_SHA256, rcgen::RsaKeySize::_2048)?)
}

/// `RSA PRIVATE KEY` (PKCS#1), as `forge.pki.privateKeyToPem` writes: the key inside the PKCS#8 wrapper.
fn pkcs1_pem(key: &KeyPair) -> Result<String, Failure> {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let (_, pkcs8) = x509_parser::der_parser::parse_der(key.serialized_der()).map_err(|_| "Invalid PKCS#8 key")?;
    let inner = pkcs8.as_sequence()?.get(2).ok_or("Invalid PKCS#8 key")?.as_slice()?;
    let body = STANDARD.encode(inner);
    let lines: Vec<_> = body.as_bytes().chunks(64).map(|l| std::str::from_utf8(l).unwrap_or_default()).collect();
    Ok(format!("-----BEGIN RSA PRIVATE KEY-----\n{}\n-----END RSA PRIVATE KEY-----\n", lines.join("\n")))
}

#[cfg(test)]
mod tests;
