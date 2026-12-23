use crate::{Profile, expand_home};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};

/// Only declarative options are read. Never execute Match exec, ProxyCommand or a shell.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AuthOptions {
    pub files: Vec<String>,
    pub agent: Option<String>,
    pub identities_only: bool,
    pub batch: bool,
    pub preferred: Option<String>,
    pub disabled: Vec<String>,
}

#[derive(Default)]
struct Options {
    values: BTreeMap<String, String>,
    files: Vec<String>,
}
impl Options {
    fn get(&self, key: &str) -> Option<&str> {
        self.values.get(key).map(String::as_str)
    }
    fn auth(&self) -> AuthOptions {
        let is = |k, v| self.get(k).is_some_and(|s| s.eq_ignore_ascii_case(v));
        let mut disabled = Vec::new();
        for (key, method) in [
            ("pubkeyauthentication", "publickey"),
            ("passwordauthentication", "password"),
            ("kbdinteractiveauthentication", "keyboard-interactive"),
        ] {
            if is(key, "no") {
                disabled.push(method.to_owned());
            }
        }
        AuthOptions {
            files: self.files.clone(),
            agent: self.get("identityagent").map(str::to_owned),
            identities_only: is("identitiesonly", "yes"),
            batch: is("batchmode", "yes"),
            preferred: self
                .get("preferredauthentications")
                .map(str::to_ascii_lowercase),
            disabled,
        }
    }
}

// Match a single OpenSSH Host pattern. A negated match vetoes the whole block.
fn matches_pattern(pattern: &str, name: &str) -> bool {
    let (p, n) = (pattern.as_bytes(), name.as_bytes());
    let (mut i, mut j, mut star) = (0, 0, None);
    while j < n.len() {
        if p.get(i) == Some(&b'*') {
            i += 1;
            star = Some((i, j));
        } else if p
            .get(i)
            .is_some_and(|c| *c == b'?' || c.eq_ignore_ascii_case(&n[j]))
        {
            i += 1;
            j += 1;
        } else if let Some((resume, start)) = star {
            i = resume;
            j = start + 1;
            star = Some((resume, j));
        } else {
            return false;
        }
    }
    p[i..].iter().all(|&c| c == b'*')
}

fn lines(text: &str) -> impl Iterator<Item = (String, &str)> {
    text.lines().filter_map(|raw| {
        let line = raw.split('#').next()?.trim();
        let (key, value) = line.split_once([' ', '\t', '='])?;
        let key = match key.to_ascii_lowercase().as_str() {
            "challengeresponseauthentication" => "kbdinteractiveauthentication".to_owned(),
            s => s.to_owned(),
        };
        Some((
            key,
            value.trim_start_matches([' ', '\t', '=']).trim_matches('"'),
        ))
    })
}

fn resolve(text: &str, alias: &str, home: &str) -> Options {
    let mut opts = Options::default();
    let mut active = true;
    for (key, value) in lines(text) {
        match key.as_str() {
            "host" => {
                active = false;
                for name in value.split_whitespace() {
                    if let Some(excluded) = name.strip_prefix('!') {
                        if matches_pattern(excluded, alias) {
                            active = false;
                            break;
                        }
                    } else if matches_pattern(name, alias) {
                        active = true;
                    }
                }
            }
            "match" => active = false,
            _ if !active || value.is_empty() => {}
            "identityfile" => {
                let file = expand_home(value, home);
                if !opts.files.contains(&file) {
                    opts.files.push(file);
                }
            }
            "hostname"
            | "port"
            | "user"
            | "proxyjump"
            | "proxycommand"
            | "identityagent"
            | "identitiesonly"
            | "preferredauthentications"
            | "batchmode"
            | "pubkeyauthentication"
            | "passwordauthentication"
            | "kbdinteractiveauthentication" => {
                opts.values.entry(key).or_insert_with(|| value.to_owned());
            }
            _ => {}
        }
    }
    opts
}

/// A display name is not necessarily an SSH alias. Never apply another host's identity.
pub fn auth_options(text: &str, profile: &Profile, home: &str) -> AuthOptions {
    let named = resolve(text, &profile.name, home);
    if named
        .get("hostname")
        .unwrap_or(&profile.name)
        .eq_ignore_ascii_case(&profile.host)
    {
        named.auth()
    } else {
        resolve(text, &profile.host, home).auth()
    }
}

pub fn import_config(text: &str, home: &str) -> Result<Vec<Profile>> {
    let aliases = lines(text)
        .filter(|(key, _)| key == "host")
        .flat_map(|(_, v)| v.split_whitespace())
        .filter(|s| !s.contains(['*', '?', '!']));
    let mut seen = HashSet::new();
    let mut result = Vec::new();
    for name in aliases {
        if !seen.insert(name) {
            continue;
        }
        let opts = resolve(text, name, home);
        if opts.get("proxycommand").is_some() {
            continue;
        }
        let mut p = Profile {
            name: name.to_owned(),
            group: "SSH Config".into(),
            host: opts.get("hostname").unwrap_or(name).to_owned(),
            auth: Some(Box::new(opts.auth())),
            ..Profile::default()
        };
        if let Some(user) = opts.get("user") {
            p.user = user.to_owned();
        }
        if let Some(port) = opts.get("port") {
            p.port = port.parse().context("SSH Config 中端口无效")?;
        }
        if let Some(key) = opts.files.iter().find(|s| !s.eq_ignore_ascii_case("none")) {
            p.key.clone_from(key);
        }
        if let Some(jump) = opts
            .get("proxyjump")
            .filter(|s| !s.eq_ignore_ascii_case("none"))
        {
            p.jump = jump.to_owned();
        }
        p.validate()?;
        result.push(p);
    }
    ensure!(!result.is_empty(), "没有找到可导入的 Host 别名");
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn imports_aliases_and_defaults() {
        let p=import_config("Host gpu1 gpu2\n  Port=2222\n  IdentityFile \"~/.ssh/team key\"\n  ProxyJump bastion\nHost *\n User deploy", "/Users/test").unwrap();
        assert_eq!(p.len(), 2);
        assert_eq!(p[0].port, 2222);
        assert_eq!(p[1].user, "deploy");
        assert_eq!(p[0].key, "/Users/test/.ssh/team key");
        assert_eq!(p[1].jump, "bastion");
    }
    #[test]
    fn skips_commands_and_wildcards() {
        assert!(
            import_config(
                "Host *\nHost x\n ProxyCommand thing\nMatch exec bad\n User z",
                "/"
            )
            .is_err()
        );
    }
    #[test]
    fn auth_directives_and_negated_groups() {
        let text = "Host gpu1 gpu2\n IdentityFile ~/.ssh/first\n IdentityFile ~/.ssh/other\n IdentityAgent none\n Host gpu? !gpu2\n IdentitiesOnly yes\n BatchMode yes\n Host *\n IdentityAgent /ignored\n PreferredAuthentications publickey,password\n PasswordAuthentication no\n ChallengeResponseAuthentication no";
        let p = import_config(text, "/tmp/sample").unwrap();
        let a = p[0].auth.as_ref().unwrap();
        assert_eq!(
            a.files,
            ["/tmp/sample/.ssh/first", "/tmp/sample/.ssh/other"]
        );
        assert_eq!(a.agent.as_deref(), Some("none"));
        assert!(a.identities_only && a.batch);
        assert_eq!(a.disabled, ["password", "keyboard-interactive"]);
        assert_eq!(a.preferred.as_deref(), Some("publickey,password"));
        assert!(!p[1].auth.as_ref().unwrap().identities_only);
    }
    #[test]
    fn old_profile_uses_host_not_unrelated_label() {
        let p = Profile {
            name: "office".into(),
            host: "server".into(),
            ..Default::default()
        };
        let a = auth_options(
            "Host office\n IdentityFile /wrong\nHost server\n IdentityFile none",
            &p,
            "/tmp",
        );
        assert_eq!(a.files, ["none"]);
    }
}
