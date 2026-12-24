//! The configuration of one pod, from environment variables. Models and Teams read their own.

use std::{collections::BTreeMap, net::SocketAddr, path::PathBuf};

use switchboard_artifacts as artifacts;
use switchboard_core::repeat;
use switchboard_sandbox::{
    aca::{AcaConfig, DiskImage, HookRouting, Vnet},
    docker::DockerConfig,
};
use url::{Host, Url};

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct ConfigError(String);

const DEFAULT_LOOP_MINUTES: u32 = 5;
const DEFAULT_TIMEZONE: &str = "Europe/Berlin";

type Result<T> = std::result::Result<T, ConfigError>;

fn error(text: impl Into<String>) -> ConfigError {
    ConfigError(text.into())
}

/// The version of the image; a build on a developer's machine has none.
pub fn version() -> String {
    std::env::var("SWITCHBOARD_VERSION").unwrap_or_else(|_| "dev".to_owned())
}

/// How people sign in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SignIn {
    /// Microsoft Entra ID: one app registration serves the web app and the API.
    Entra {
        tenant_id: String,
        client_id: String,
    },
    /// Nobody signs in and everyone is an admin: only for a server that listens on this machine alone.
    Open,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SandboxConfig {
    Aca(Box<AcaConfig>),
    Docker(DockerConfig),
}

/// It has no `Debug`, so that its secrets cannot end up in a log.
#[derive(Clone)]
pub struct Config {
    pub listen: SocketAddr,
    /// Where people and services reach this installation.
    pub public_url: Url,
    pub database_url: String,
    pub master_key: String,
    pub sign_in: SignIn,
    /// The token the cluster gives the pod. The app registration trusts it in place of a secret when people sign in
    /// for an MCP client.
    pub federated_token_file: Option<PathBuf>,
    pub sandboxes: SandboxConfig,
    /// Where the sandboxes' egress proxies reach the hook.
    pub egress_hook_url: Url,
    /// The MCP servers that may get tokens of Switchboard's own identity, and the app registration of each.
    pub mcp_identity_servers: BTreeMap<String, String>,
    /// How often an agent's loop may come back at most.
    pub min_loop_minutes: u32,
    /// Where days begin for budgets, and what loops and agents take the time from. The name of an IANA time zone.
    pub timezone: String,
    /// The Lighttable that keeps artifacts; without it agents have no tools for them.
    pub lighttable: Option<artifacts::Config>,
    /// The built web app; without it only the API is served.
    pub web_dir: Option<PathBuf>,
}

impl Config {
    pub fn from_env() -> Result<Self> {
        Self::from_lookup(|name| std::env::var(name).ok())
    }

    pub fn from_lookup(lookup: impl Fn(&str) -> Option<String>) -> Result<Self> {
        let get = |name: &str| {
            lookup(name)
                .map(|value| value.trim().to_owned())
                .filter(|value| !value.is_empty())
        };
        let required = |name: &str| get(name).ok_or_else(|| error(format!("{name} is required")));
        let listen: SocketAddr = get("LISTEN")
            .as_deref()
            .unwrap_or("127.0.0.1:8080")
            .parse()
            .map_err(|_| error("LISTEN: an address and a port, such as 0.0.0.0:8080"))?;
        let is_local = listen.ip().is_loopback();
        let public_url = web_address("PUBLIC_URL", &required("PUBLIC_URL")?)?;
        let sign_in = match (get("ENTRA_CLIENT_ID"), get("SIGN_IN").as_deref()) {
            (Some(client_id), None) => SignIn::Entra {
                tenant_id: required("ENTRA_TENANT_ID")?,
                client_id,
            },
            (None, Some("open")) if is_local => SignIn::Open,
            (None, Some("open")) => {
                return Err(error(
                    "SIGN_IN=open is for development: LISTEN must be an address of this machine alone",
                ));
            }
            _ => {
                return Err(error(
                    "set ENTRA_TENANT_ID and ENTRA_CLIENT_ID, or SIGN_IN=open for development",
                ));
            }
        };
        let sandboxes = match get("SANDBOX_PROVIDER").as_deref() {
            None | Some("aca") => SandboxConfig::Aca(Box::new(aca(&get)?)),
            Some("docker") if is_local => SandboxConfig::Docker(docker(&get)),
            Some("docker") => {
                return Err(error(
                    "SANDBOX_PROVIDER=docker is for development: LISTEN must be an address of this machine alone",
                ));
            }
            Some(_) => return Err(error("SANDBOX_PROVIDER: aca or docker")),
        };
        let egress_hook_url = match get("EGRESS_HOOK_URL") {
            Some(url) => web_address("EGRESS_HOOK_URL", &url)?,
            None => public_url
                .join("/hooks/egress")
                .map_err(|cause| error(format!("PUBLIC_URL: {cause}")))?,
        };
        let timezone = get("DEFAULT_TIMEZONE").unwrap_or_else(|| DEFAULT_TIMEZONE.to_owned());
        repeat::time_zone(&timezone).map_err(|_| {
            error(format!(
                "DEFAULT_TIMEZONE: '{timezone}' is no time zone; use a name such as {DEFAULT_TIMEZONE}"
            ))
        })?;
        Ok(Self {
            listen,
            public_url,
            database_url: required("DATABASE_URL")?,
            master_key: required("MASTER_KEY")?,
            sign_in,
            federated_token_file: get("AZURE_FEDERATED_TOKEN_FILE").map(PathBuf::from),
            sandboxes,
            egress_hook_url,
            mcp_identity_servers: get("MCP_IDENTITY_SERVERS")
                .map_or(Ok(BTreeMap::new()), |list| identity_servers(&list))?,
            min_loop_minutes: number(&get, "LOOP_MIN_MINUTES")?.unwrap_or(DEFAULT_LOOP_MINUTES),
            timezone,
            lighttable: lighttable(&get)?,
            web_dir: get("WEB_DIR").map(PathBuf::from),
        })
    }

    /// The installation as other programs name it: without a path and a trailing slash.
    pub fn origin(&self) -> String {
        self.public_url.origin().ascii_serialization()
    }

    /// An address of this installation.
    pub fn address(&self, path: &str) -> Url {
        self.public_url
            .join(path)
            .expect("a path joins any web address")
    }
}

/// Plain HTTP only where it cannot be overheard: on this machine.
fn web_address(name: &str, value: &str) -> Result<Url> {
    let url = Url::parse(value).map_err(|cause| error(format!("{name}: {cause}")))?;
    if url.host().is_none() {
        return Err(error(format!("{name}: an address with a host")));
    }
    match url.scheme() {
        "https" => Ok(url),
        "http" if is_loopback(&url) => Ok(url),
        _ => Err(error(format!("{name}: it must start with https://"))),
    }
}

fn is_loopback(url: &Url) -> bool {
    match url.host() {
        Some(Host::Domain(domain)) => domain == "localhost",
        Some(Host::Ipv4(address)) => address.is_loopback(),
        Some(Host::Ipv6(address)) => address.is_loopback(),
        None => false,
    }
}

fn lighttable(get: &impl Fn(&str) -> Option<String>) -> Result<Option<artifacts::Config>> {
    let Some(url) = get("LIGHTTABLE_URL") else {
        return Ok(None);
    };
    let public_url = web_address("LIGHTTABLE_URL", &url)?;
    // inside a cluster services talk to each other without TLS
    let internal_url = get("LIGHTTABLE_INTERNAL_URL")
        .map(|url| {
            Url::parse(&url)
                .ok()
                .filter(|url| matches!(url.scheme(), "http" | "https") && url.has_host())
                .ok_or_else(|| error("LIGHTTABLE_INTERNAL_URL: a web address"))
        })
        .transpose()?;
    let client_id = get("LIGHTTABLE_CLIENT_ID");
    if client_id.as_deref().is_some_and(|id| !uuid_like(id)) {
        return Err(error(
            "LIGHTTABLE_CLIENT_ID: the client ID of Lighttable's app registration",
        ));
    }
    let is_local = is_loopback(internal_url.as_ref().unwrap_or(&public_url));
    if client_id.is_none() && !is_local {
        return Err(error(
            "LIGHTTABLE_CLIENT_ID is required for a Lighttable that is not on this machine",
        ));
    }
    Ok(Some(artifacts::Config {
        public_url,
        internal_url,
        client_id,
    }))
}

/// `<address>=<client ID>`, separated by commas.
fn identity_servers(list: &str) -> Result<BTreeMap<String, String>> {
    list.split(',')
        .map(|entry| {
            let parts = entry.trim().rsplit_once('=');
            parts
                .filter(|(url, app)| Url::parse(url).is_ok() && uuid_like(app))
                .map(|(url, app)| (url.to_owned(), app.to_owned()))
                .ok_or_else(|| {
                    error("MCP_IDENTITY_SERVERS: <address of the server>=<client ID of its app registration>, …")
                })
        })
        .collect()
}

/// Client IDs are GUIDs. Names like `https://management.azure.com` would get tokens for Azure itself.
fn uuid_like(text: &str) -> bool {
    text.len() == 36
        && text
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() || byte == b'-')
}

fn aca(get: &impl Fn(&str) -> Option<String>) -> Result<AcaConfig> {
    let required = |name: &str| {
        get(name).ok_or_else(|| {
            error(format!(
                "{name} is required (or set SANDBOX_PROVIDER=docker)"
            ))
        })
    };
    let mut config = AcaConfig::new(required("SANDBOX_GROUP")?, required("SANDBOX_REGION")?);
    if let Some(owner) = get("SANDBOX_OWNER") {
        config.owner = owner;
    }
    config.image = match (get("SANDBOX_IMAGE_ID"), get("SANDBOX_IMAGE")) {
        (Some(id), _) => DiskImage::Private(id),
        (None, Some(name)) => DiskImage::Public(name),
        (None, None) => config.image,
    };
    if let Some(cpu) = number(get, "SANDBOX_CPU_MILLICORES")? {
        config.cpu_millicores = cpu;
    }
    if let Some(memory) = number(get, "SANDBOX_MEMORY_MIB")? {
        config.memory_mib = memory;
    }
    config.disk_gib = number(get, "SANDBOX_DISK_GIB")?;
    if let Some(connection) = get("SANDBOX_VNET_CONNECTION") {
        let hook_routing = match get("SANDBOX_HOOK_ROUTING").as_deref() {
            None | Some("vnet") => HookRouting::Vnet,
            Some("default") => HookRouting::Default,
            Some(_) => return Err(error("SANDBOX_HOOK_ROUTING: vnet or default")),
        };
        config.vnet = Some(Vnet {
            connection,
            hook_routing,
        });
    }
    if let Some(headers) = get("SANDBOX_HOOK_HEADERS") {
        config.hook_headers.extend(
            headers
                .split(',')
                .map(|name| name.trim().to_ascii_lowercase())
                .filter(|name| !name.is_empty()),
        );
    }
    Ok(config)
}

fn docker(get: &impl Fn(&str) -> Option<String>) -> DockerConfig {
    let default = DockerConfig::default();
    DockerConfig {
        image: get("SANDBOX_IMAGE").unwrap_or(default.image),
        owner: get("SANDBOX_OWNER").unwrap_or(default.owner),
    }
}

fn number(get: &impl Fn(&str) -> Option<String>, name: &str) -> Result<Option<u32>> {
    get(name)
        .map(|value| {
            value
                .parse()
                .ok()
                .filter(|number| *number > 0)
                .ok_or_else(|| error(format!("{name}: a whole number above 0")))
        })
        .transpose()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn load(variables: &[(&str, &str)]) -> Result<Config> {
        let base = [
            ("PUBLIC_URL", "https://agents.example.com"),
            ("DATABASE_URL", "postgres://localhost/switchboard"),
            ("MASTER_KEY", "key"),
            ("LISTEN", "0.0.0.0:8080"),
            ("SANDBOX_GROUP", "group"),
            ("SANDBOX_REGION", "westeurope"),
        ];
        Config::from_lookup(|name| {
            base.iter()
                .chain(variables)
                .rev()
                .find(|(known, _)| *known == name)
                .map(|(_, value)| (*value).to_owned())
        })
    }

    const ENTRA: [(&str, &str); 2] = [("ENTRA_TENANT_ID", "tenant"), ("ENTRA_CLIENT_ID", "app")];

    #[test]
    fn a_deployment_needs_entra_and_azure_sandboxes() {
        let config = load(&ENTRA).expect("valid");
        assert_eq!(
            config.egress_hook_url.as_str(),
            "https://agents.example.com/hooks/egress"
        );
        assert!(matches!(config.sandboxes, SandboxConfig::Aca(_)));
        assert!(load(&[]).is_err(), "nobody may forget the sign-in");
    }

    #[test]
    fn development_modes_need_a_local_address() {
        let open = ("SIGN_IN", "open");
        let docker = ("SANDBOX_PROVIDER", "docker");
        assert!(load(&[open]).is_err());
        assert!(load(&[ENTRA[0], ENTRA[1], docker]).is_err());
        let local = load(&[open, docker, ("LISTEN", "127.0.0.1:8080")]).expect("valid");
        assert_eq!(local.sign_in, SignIn::Open);
        assert!(
            load(&[ENTRA[0], ENTRA[1], open, ("LISTEN", "127.0.0.1:8080")]).is_err(),
            "two ways to sign in contradict each other"
        );
    }

    #[test]
    fn servers_for_the_own_identity_are_named_with_their_app() {
        let app = "00000000-0000-0000-0000-000000000000";
        let servers = |list: &str| {
            load(&[ENTRA[0], ENTRA[1], ("MCP_IDENTITY_SERVERS", list)])
                .map(|config| config.mcp_identity_servers)
        };
        let two = format!("https://a.example.com/mcp={app}, http://b:8080/mcp?x=1={app}");
        let two = servers(&two).expect("valid");
        assert_eq!(two["https://a.example.com/mcp"], app);
        assert_eq!(two["http://b:8080/mcp?x=1"], app);
        for bad in [
            "https://a.example.com/mcp",
            "https://a.example.com/mcp=https://management.azure.com",
            "https://a.example.com/mcp=",
        ] {
            assert!(servers(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn lighttable_needs_its_app_registration_unless_it_is_local() {
        let app = "00000000-0000-0000-0000-000000000000";
        let with = |variables: &[(&str, &str)]| {
            load(&[&ENTRA, variables].concat()).map(|config| config.lighttable)
        };
        assert_eq!(with(&[]), Ok(None));
        let url = ("LIGHTTABLE_URL", "https://lighttable.example.com");
        let inside = ("LIGHTTABLE_INTERNAL_URL", "http://lighttable:8080");
        let config = with(&[url, inside, ("LIGHTTABLE_CLIENT_ID", app)]).expect("valid");
        let config = config.expect("a service");
        assert_eq!(
            config.public_url.as_str(),
            "https://lighttable.example.com/"
        );
        assert_eq!(
            config.internal_url.expect("another address").as_str(),
            "http://lighttable:8080/"
        );
        let local = with(&[("LIGHTTABLE_URL", "http://127.0.0.1:8190")]);
        assert_eq!(local.expect("valid").expect("a service").client_id, None);
        for bad in [
            &[url][..],
            &[url, inside],
            &[url, ("LIGHTTABLE_CLIENT_ID", "https://vault.azure.net")],
            &[
                ("LIGHTTABLE_URL", "http://lighttable.example.com"),
                ("LIGHTTABLE_CLIENT_ID", app),
            ],
            &[
                url,
                ("LIGHTTABLE_INTERNAL_URL", "lighttable"),
                ("LIGHTTABLE_CLIENT_ID", app),
            ],
        ] {
            assert!(with(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn loops_and_the_time_zone_have_defaults() {
        let with = |variable| load(&[ENTRA[0], ENTRA[1], variable]);
        let config = load(&ENTRA).expect("valid");
        assert_eq!(config.min_loop_minutes, 5);
        assert_eq!(config.timezone, "Europe/Berlin");
        let config = with(("LOOP_MIN_MINUTES", "15")).expect("valid");
        assert_eq!(config.min_loop_minutes, 15);
        assert!(with(("LOOP_MIN_MINUTES", "0")).is_err());
        assert_eq!(
            with(("DEFAULT_TIMEZONE", "UTC")).expect("valid").timezone,
            "UTC"
        );
        assert!(with(("DEFAULT_TIMEZONE", "Mars/Base")).is_err());
    }

    #[test]
    fn addresses_outside_this_machine_are_encrypted() {
        for bad in ["http://agents.example.com", "agents.example.com", "ftp://x"] {
            assert!(
                load(&[ENTRA[0], ENTRA[1], ("PUBLIC_URL", bad)]).is_err(),
                "{bad}"
            );
        }
    }
}
