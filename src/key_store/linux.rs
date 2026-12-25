use std::collections::HashMap;

use zbus::{
    blocking::{Connection, Proxy, connection::Builder, fdo::DBusProxy},
    names::OwnedUniqueName,
    zvariant::{OwnedObjectPath, OwnedValue, Value},
};

use super::*;

const DESTINATION: &str = "org.freedesktop.secrets";
const ROOT: &str = "/org/freedesktop/secrets";
const SERVICE_INTERFACE: &str = "org.freedesktop.Secret.Service";
const COLLECTION_INTERFACE: &str = "org.freedesktop.Secret.Collection";
const ITEM_INTERFACE: &str = "org.freedesktop.Secret.Item";
type Secret = (OwnedObjectPath, Vec<u8>, Vec<u8>, String);

fn bus_error(error: zbus::Error) -> WhyChangedError {
    let name = match &error {
        zbus::Error::MethodError(name, _, _) => name.as_str(),
        _ => "",
    };
    WhyChangedError::Key(match name {
        "org.freedesktop.DBus.Error.AccessDenied" | "org.freedesktop.DBus.Error.AuthFailed" => {
            "Secret Service access denied"
        }
        "org.freedesktop.Secret.Error.IsLocked" => {
            "Secret Service is locked or requires interaction"
        }
        "org.freedesktop.Secret.Error.Cancelled" | "org.freedesktop.Secret.Error.Canceled" => {
            "Secret Service access cancelled"
        }
        _ => {
            "Secret Service unavailable (set WHICHANGED_KEY_BACKEND=file for a new file-backed history)"
        }
    })
}

struct Service {
    conn: Connection,
    owner: OwnedUniqueName,
}

impl Service {
    fn connect() -> Result<Self> {
        let address = zbus::Address::session().map_err(bus_error)?;
        if !matches!(address.transport(), zbus::address::Transport::Unix(_)) {
            return Err(WhyChangedError::Key(
                "Secret Service requires a local Unix D-Bus socket",
            ));
        }
        let conn = Builder::address(address)
            .and_then(Builder::build)
            .map_err(bus_error)?;
        // Bind all calls to one unique owner. Never activate a service that might
        // launch a first-run dialog, or send secrets to a replacement service.
        let bus =
            DBusProxy::new(&conn).map_err(|_| WhyChangedError::Key("session bus unavailable"))?;
        let owner = bus.get_name_owner(DESTINATION.try_into().expect("valid bus name"))
            .map_err(|_| WhyChangedError::Key("no active Secret Service (set WHICHANGED_KEY_BACKEND=file for a new file-backed history)"))?;
        Ok(Self { conn, owner })
    }

    fn proxy(&self, path: &str, interface: &'static str) -> Result<Proxy<'static>> {
        Proxy::new_owned(
            self.conn.clone(),
            self.owner.clone(),
            path.to_owned(),
            interface,
        )
        .map_err(bus_error)
    }
}

fn attributes(account: &str) -> HashMap<&str, &str> {
    HashMap::from([("application", SERVICE), ("account", account)])
}

struct Session<'a> {
    service: &'a Service,
    path: OwnedObjectPath,
}

impl<'a> Session<'a> {
    fn open(service: &'a Service, proxy: &Proxy<'_>) -> Result<Self> {
        // The session travels over the per-user local D-Bus socket. The provider
        // handles encryption of the credential at rest.
        let (_, path): (OwnedValue, OwnedObjectPath) = proxy
            .call("OpenSession", &("plain", Value::from("")))
            .map_err(bus_error)?;
        Ok(Self { service, path })
    }
}

impl Drop for Session<'_> {
    fn drop(&mut self) {
        if let Ok(session) = self
            .service
            .proxy(self.path.as_str(), "org.freedesktop.Secret.Session")
        {
            let _ = session.call_noreply("Close", &());
        }
    }
}

pub(super) fn read(account: &str) -> Result<Option<Key>> {
    let bus = Service::connect()?;
    let service = bus.proxy(ROOT, SERVICE_INTERFACE)?;
    let (unlocked, locked): (Vec<OwnedObjectPath>, Vec<OwnedObjectPath>) = service
        .call("SearchItems", &attributes(account))
        .map_err(bus_error)?;
    match (unlocked.as_slice(), locked.as_slice()) {
        ([], []) => Ok(None),
        ([item], []) => {
            let session = Session::open(&bus, &service)?;
            let item = bus.proxy(item.as_str(), ITEM_INTERFACE)?;
            let (session_path, _, bytes, _): Secret =
                item.call("GetSecret", &session.path).map_err(bus_error)?;
            if session_path != session.path {
                return Err(WhyChangedError::Key("invalid Secret Service session"));
            }
            decode_key(bytes).map(Some)
        }
        ([], [_]) => Err(WhyChangedError::Key(
            "Secret Service is locked or requires interaction",
        )),
        _ => Err(WhyChangedError::Key(
            "multiple matching Secret Service credentials",
        )),
    }
}

pub(super) fn create(account: &str, key: &Key) -> Result<()> {
    let bus = Service::connect()?;
    let service = bus.proxy(ROOT, SERVICE_INTERFACE)?;
    let path: OwnedObjectPath = service
        .call("ReadAlias", &("default",))
        .map_err(bus_error)?;
    if path.as_str() == "/" {
        return Err(WhyChangedError::Key(
            "Secret Service has no default collection",
        ));
    }
    let collection = bus.proxy(path.as_str(), COLLECTION_INTERFACE)?;
    if collection
        .get_property::<bool>("Locked")
        .map_err(bus_error)?
    {
        return Err(WhyChangedError::Key(
            "Secret Service is locked or requires interaction",
        ));
    }
    let session = Session::open(&bus, &service)?;
    let properties = HashMap::from([
        (
            "org.freedesktop.Secret.Item.Label",
            Value::from("WhyChanged fingerprint key"),
        ),
        (
            "org.freedesktop.Secret.Item.Attributes",
            Value::from(attributes(account)),
        ),
    ]);
    let secret: Secret = (
        session.path.clone(),
        Vec::new(),
        key.to_vec(),
        "application/octet-stream".into(),
    );
    let (item, prompt): (OwnedObjectPath, OwnedObjectPath) = collection
        .call("CreateItem", &(properties, secret, false))
        .map_err(bus_error)?;
    check_create_reply(item.as_str(), prompt.as_str())
}

fn check_create_reply(item: &str, prompt: &str) -> Result<()> {
    if prompt != "/" {
        // Never invoke the prompt's Prompt() method.
        Err(WhyChangedError::Key("Secret Service requires interaction"))
    } else if item == "/" {
        Err(WhyChangedError::Key(
            "Secret Service did not create a credential",
        ))
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn create_rejects_prompt_and_missing_item_replies() {
        assert!(check_create_reply("/", "/secret/prompt").is_err());
        assert!(check_create_reply("/", "/").is_err());
        check_create_reply("/secret/item", "/").unwrap();
    }
}
