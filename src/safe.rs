//! Encrypted records keyed by protocol and profile. No plaintext export.
use crate::{i18n::tr, profile_data::ProfileData};
use chacha20poly1305::{
    KeyInit, XChaCha20Poly1305,
    aead::{AeadInPlace, Key},
};
use crossterm::{
    event::{self, Event, KeyCode, KeyEvent, KeyModifiers},
    terminal,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    io::{self, IsTerminal, Write},
};
use zeroize::Zeroizing;

pub(crate) type Secret = Zeroizing<String>;
const LIMIT: usize = 1024;
const MASTER: &str = "Safe passphrase (12+ characters)";
const FAILURE: &str = "Cannot unlock this Safe entry. Check the passphrase and SSH profile.";

#[derive(Default, Deserialize, Serialize)]
struct Safe(BTreeMap<String, Record>);

#[derive(Deserialize, Serialize)]
struct Record {
    salt: [u8; 16],
    nonce: [u8; 24],
    sealed: Vec<u8>,
}

impl ProfileData for Safe {
    const FILE: &'static str = "safe.json";
    const LIMIT: u64 = 65536;
    const TOO_LARGE: &'static str = "profile file exceeds 64 KiB";
}

fn failure() -> io::Error {
    io::Error::other(tr(FAILURE))
}

fn scope(protocol: &str, name: &str) -> String {
    format!(
        "{:x}",
        Sha256::digest(format!("Farma Safe v1\0{protocol}\0{name}"))
    )
}

fn cipher(master: &str, salt: &[u8]) -> io::Result<XChaCha20Poly1305> {
    let mut key = Zeroizing::new([0u8; 32]);
    scrypt::scrypt(
        master.as_bytes(),
        salt,
        &scrypt::Params::recommended(),
        &mut *key,
    )
    .map_err(|_| failure())?;
    Ok(XChaCha20Poly1305::new(
        Key::<XChaCha20Poly1305>::from_slice(&*key),
    ))
}

impl Record {
    fn seal(scope: &str, master: &str, endpoint: &str, password: &str) -> io::Result<Self> {
        let mut salt = [0; 16];
        let mut nonce = [0; 24];
        getrandom::fill(&mut salt)
            .and_then(|()| getrandom::fill(&mut nonce))
            .map_err(|_| failure())?;
        let mut bytes = Zeroizing::new(Vec::with_capacity(endpoint.len() + password.len() + 17));
        bytes.extend_from_slice(endpoint.as_bytes());
        bytes.push(0);
        bytes.extend_from_slice(password.as_bytes());
        cipher(master, &salt)?
            .encrypt_in_place((&nonce).into(), scope.as_bytes(), &mut *bytes)
            .map_err(|_| failure())?;
        Ok(Self {
            salt,
            nonce,
            sealed: std::mem::take(&mut *bytes),
        })
    }

    fn open(&self, scope: &str, master: &str) -> io::Result<Zeroizing<Vec<u8>>> {
        let mut bytes = Zeroizing::new(self.sealed.clone());
        cipher(master, &self.salt)?
            .decrypt_in_place((&self.nonce).into(), scope.as_bytes(), &mut *bytes)
            .map_err(|_| failure())?;
        Ok(bytes)
    }
}

pub(crate) fn contains(alias: &str) -> io::Result<bool> {
    Ok(Safe::load()?.0.contains_key(&scope("sftp", alias)))
}

pub(crate) fn unlock(alias: &str, endpoint: &str, master: &str) -> io::Result<Secret> {
    let id = scope("sftp", alias);
    let safe = Safe::load()?;
    let bytes = safe.0.get(&id).ok_or_else(failure)?.open(&id, master)?;
    let (address, password) = std::str::from_utf8(&bytes)
        .ok()
        .and_then(|v| v.split_once('\0'))
        .ok_or_else(failure)?;
    if address != endpoint {
        return Err(failure());
    }
    Ok(Secret::new(password.to_owned()))
}

pub(crate) enum Task {
    Unlock(Secret),
    Set(Secret, Secret),
    Remove(Secret),
}

impl Task {
    pub(crate) fn change(
        self,
        protocol: &str,
        name: &str,
        cancel: &std::sync::atomic::AtomicBool,
    ) -> io::Result<()> {
        let id = scope(protocol, name);
        let master = match &self {
            Self::Set(_, m) | Self::Remove(m) => m,
            Self::Unlock(_) => return Err(failure()),
        };
        let mut error = None;
        let endpoint = if matches!(self, Self::Set(..)) && matches!(protocol, "sftp" | "ssh") {
            crate::sftp::endpoint(name)?.binding()
        } else {
            String::new()
        };
        Safe::change(|safe| {
            let mut change = || -> io::Result<()> {
                if let Some(record) = safe.0.get(&id) {
                    record.open(&id, master)?;
                }
                if let Self::Set(password, _) = &self {
                    safe.0
                        .insert(id.clone(), Record::seal(&id, master, &endpoint, password)?);
                } else {
                    safe.0.remove(&id).ok_or_else(failure)?;
                }
                Ok(())
            };
            error = change().err();
            error.is_none() && !cancel.load(std::sync::atomic::Ordering::Relaxed)
        })?;
        error.map_or(Ok(()), Err)
    }
}

#[derive(Clone, Copy)]
pub(crate) enum Mode {
    Unlock,
    Set,
    Remove,
}

pub(crate) struct Prompt {
    mode: Mode,
    input: Secret,
    password: Option<Secret>,
    master: Option<Secret>,
}

fn field() -> Secret {
    Secret::new(String::with_capacity(LIMIT))
}

impl Prompt {
    pub(crate) fn new(mode: Mode) -> Self {
        Self {
            mode,
            input: field(),
            password: None,
            master: None,
        }
    }

    pub(crate) fn label(&self) -> &'static str {
        tr(match self.mode {
            Mode::Unlock => "Unlock Safe",
            Mode::Remove => "Forget password · Enter Safe passphrase",
            Mode::Set if self.password.is_none() => "New remote password",
            Mode::Set if self.master.is_none() => MASTER,
            Mode::Set => "Repeat Safe passphrase",
        })
    }

    pub(crate) fn masked(&self) -> String {
        "*".repeat(self.input.chars().count().min(32))
    }

    pub(crate) fn paste(&mut self, text: &str) {
        if self.input.len() + text.len() <= LIMIT && !text.chars().any(char::is_control) {
            self.input.push_str(text);
        }
    }

    pub(crate) fn key(&mut self, key: KeyEvent) -> io::Result<Option<Task>> {
        match key.code {
            KeyCode::Backspace | KeyCode::Delete => {
                self.input.pop();
            }
            KeyCode::Char(c)
                if key.modifiers.difference(KeyModifiers::SHIFT).is_empty()
                    && !c.is_control()
                    && self.input.len() + c.len_utf8() <= LIMIT =>
            {
                self.input.push(c);
            }
            KeyCode::Enter if !self.input.is_empty() => {
                let value = std::mem::replace(&mut self.input, field());
                match self.mode {
                    Mode::Unlock => return Ok(Some(Task::Unlock(value))),
                    Mode::Remove => return Ok(Some(Task::Remove(value))),
                    Mode::Set if self.password.is_none() => self.password = Some(value),
                    Mode::Set if self.master.is_none() => {
                        if value.chars().count() < 12 {
                            return Err(io::Error::other(tr(MASTER)));
                        }
                        self.master = Some(value);
                    }
                    Mode::Set => {
                        if self.master.as_ref() != Some(&value) {
                            return Err(failure());
                        }
                        return Ok(Some(Task::Set(
                            self.password.take().ok_or_else(failure)?,
                            value,
                        )));
                    }
                }
            }
            _ => {}
        }
        Ok(None)
    }
}

pub(crate) const USAGE: &str = "Usage: farma --safe set|remove sftp|ssh|ftp|ftps PROFILE";

pub(crate) fn command() -> io::Result<()> {
    struct Restore;
    impl Drop for Restore {
        fn drop(&mut self) {
            let _ = terminal::disable_raw_mode();
        }
    }

    let usage = || io::Error::other(tr(USAGE));
    let args = std::env::args_os()
        .skip(2)
        .map(|s| s.into_string().map_err(|_| usage()))
        .collect::<io::Result<Vec<_>>>()?;
    let [action, protocol, name] = &args[..] else {
        return Err(usage());
    };
    if !matches!(protocol.as_str(), "sftp" | "ssh" | "ftp" | "ftps") || !crate::sftp::alias(name) {
        return Err(usage());
    }
    let mut prompt = Prompt::new(match action.as_str() {
        "set" => Mode::Set,
        "remove" => Mode::Remove,
        _ => return Err(usage()),
    });
    if !io::stdin().is_terminal() || !io::stderr().is_terminal() {
        return Err(io::Error::other(tr("A terminal is required.")));
    }
    terminal::enable_raw_mode()?;
    let restore = Restore;
    let task = loop {
        eprint!("\r\n{}   ", prompt.label());
        io::stderr().flush()?;
        let label = prompt.label();
        let mut task = None;
        while prompt.label() == label {
            if let Event::Key(key) = event::read()? {
                if key.code == KeyCode::Esc || crate::control_c(key) {
                    return Err(io::Error::other(tr("operation cancelled")));
                }
                task = prompt.key(key)?;
                if task.is_some() {
                    break;
                }
            }
        }
        if let Some(task) = task {
            break task;
        }
    };
    drop(restore);
    eprintln!();
    task.change(protocol, name, &std::sync::atomic::AtomicBool::new(false))?;
    eprintln!("{}", tr("Safe updated."));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn safe_authenticates_the_ciphertext_profile_and_protocol() {
        let id = scope("ftp", "demo");
        let master = "test-only passphrase";
        let mut record = Record::seal(&id, master, "", "synthetic secret").unwrap();
        assert_eq!(&**record.open(&id, master).unwrap(), b"\0synthetic secret");
        assert!(record.open(&scope("ftps", "demo"), master).is_err());
        assert!(record.open(&scope("ftp", "another"), master).is_err());
        record.sealed[0] ^= 1;
        assert!(record.open(&id, master).is_err());
    }
}
