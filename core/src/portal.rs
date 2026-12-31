use futures_core::Stream;
use std::collections::HashMap;
use std::io;
use std::pin::Pin;
use zbus::{DynamicType, OwnedVariant};

const DESTINATION: &str = "org.freedesktop.portal.Desktop";
const PATH: &str = "/org/freedesktop/portal/desktop";

pub fn token(purpose: &str) -> String {
    format!("reticle_{purpose}_{}", std::process::id())
}

pub async fn proxy<'a>(conn: &zbus::Connection, interface: &'a str) -> io::Result<zbus::Proxy<'a>> {
    zbus::Proxy::new(conn, DESTINATION, PATH, interface)
        .await
        .map_err(io::Error::other)
}

// Subscribe to the predicted portal Request path before calling the method so fast replies
// aren't missed.
pub async fn request<B>(
    conn: &zbus::Connection,
    interface: &str,
    method: &str,
    token: &str,
    body: &B,
) -> io::Result<HashMap<String, OwnedVariant>>
where
    B: serde::Serialize + DynamicType,
{
    let sender = conn
        .unique_name()
        .ok_or_else(|| io::Error::other("no D-Bus unique name"))?
        .trim_start_matches(':')
        .replace('.', "_");
    let response: zbus::Proxy<'_> = zbus::proxy::Builder::new(conn)
        .destination(DESTINATION)
        .path(format!("{PATH}/request/{sender}/{token}"))
        .interface("org.freedesktop.portal.Request")
        .cache_properties(zbus::proxy::CacheProperties::No)
        .build()
        .await
        .map_err(io::Error::other)?;
    let mut stream = response
        .receive_signal("Response")
        .await
        .map_err(io::Error::other)?;
    proxy(conn, interface)
        .await?
        .call_method(method, body)
        .await
        .map_err(io::Error::other)?;
    let msg = std::future::poll_fn(|cx| Pin::new(&mut stream).poll_next(cx))
        .await
        .ok_or_else(|| io::Error::other("portal response stream ended"))?;
    let (code, results): (u32, HashMap<String, OwnedVariant>) =
        msg.body().deserialize().map_err(io::Error::other)?;
    match code {
        0 => Ok(results),
        1 => Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled")),
        _ => Err(io::Error::other(format!("the portal refused {method}"))),
    }
}
