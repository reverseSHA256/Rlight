//! Exercise the HTTP parser, upgrade, WebSocket framing and real browser without
//! binding a port. The external client suite still covers OS sockets and TCP.
use super::*;
use axum::serve::Listener;
use tokio::io::{AsyncReadExt, AsyncWriteExt, DuplexStream};
use tokio::sync::mpsc;
use tokio::time::{Duration, timeout};
use tokio_tungstenite::{WebSocketStream, client_async, tungstenite::Message as Frame};

struct Pipes(mpsc::Receiver<DuplexStream>);

impl Listener for Pipes {
    type Io = DuplexStream;
    type Addr = ();

    async fn accept(&mut self) -> (DuplexStream, ()) {
        match self.0.recv().await {
            Some(io) => (io, ()),
            None => std::future::pending().await,
        }
    }

    fn local_addr(&self) -> std::io::Result<()> {
        Ok(())
    }
}

struct Fixture {
    incoming: mpsc::Sender<DuplexStream>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Fixture {
    fn new() -> Self {
        let browser = Browser::new(rl_engine::BrowserConfig {
            workers: 1,
            ..Default::default()
        })
        .unwrap();
        let guard = Arc::new(Guard {
            token: None,
            host: "localhost".into(),
            unix: false,
            origins: vec![],
            advertise: None,
            max_message: 1 << 20,
            max_connections: 8,
            open: 0.into(),
            total: 0.into(),
            refused: 0.into(),
            messages: 0.into(),
        });
        let app = router(
            Some(Server::new(Some(browser.clone()))),
            Some(crate::bidi::Registry::new(browser)),
            guard,
        );
        let (incoming, rx) = mpsc::channel(8);
        let task = tokio::spawn(async move {
            axum::serve(
                Door::new(Pipes(rx), 8),
                app.into_make_service_with_connect_info::<Visit>(),
            )
            .await
            .unwrap();
        });
        Self { incoming, task }
    }

    async fn connect(&self) -> DuplexStream {
        let (client, server) = tokio::io::duplex(4096);
        self.incoming.send(server).await.unwrap();
        client
    }

    async fn http(&self, verb: &str, path: &str, status: u16) -> String {
        let mut io = self.connect().await;
        let request =
            format!("{verb} {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n");
        io.write_all(request.as_bytes()).await.unwrap();
        let mut response = String::new();
        io.read_to_string(&mut response).await.unwrap();
        let (headers, body) = response.split_once("\r\n\r\n").unwrap();
        assert!(
            headers.starts_with(&format!("HTTP/1.1 {status} ")),
            "{response}"
        );
        body.into()
    }

    async fn ws(&self, url: &str) -> Client {
        let (socket, response) = client_async(url, self.connect().await).await.unwrap();
        assert_eq!(response.status(), 101);
        Client { socket, id: 0 }
    }
}

struct Client {
    socket: WebSocketStream<DuplexStream>,
    id: u64,
}

impl Client {
    async fn call(&mut self, method: &str, params: Value) -> Value {
        self.id += 1;
        let request = json!({"id": self.id, "method": method, "params": params});
        self.socket
            .send(Frame::text(request.to_string()))
            .await
            .unwrap();
        loop {
            let frame = self
                .socket
                .next()
                .await
                .expect("server disconnected")
                .unwrap();
            let reply: Value = serde_json::from_str(frame.to_text().unwrap()).unwrap();
            if reply.get("id").is_none() {
                continue;
            } // unsolicited protocol event
            assert_eq!(reply["id"], self.id, "{reply}");
            assert!(reply.get("error").is_none(), "{method}: {reply}");
            return reply["result"].clone();
        }
    }
}

#[tokio::test]
async fn http_target_lifecycle() {
    timeout(Duration::from_secs(10), async {
        let app = Fixture::new();
        app.http("GET", "/json/new", 405).await;
        let created: Value =
            serde_json::from_str(&app.http("PUT", "/json/new", 200).await).unwrap();
        let id = created["id"].as_str().unwrap();
        let list: Value = serde_json::from_str(&app.http("GET", "/json/list", 200).await).unwrap();
        assert!(list.as_array().unwrap().iter().any(|page| page["id"] == id));
        app.http("GET", &format!("/json/activate/{id}"), 200).await;
        app.http("GET", &format!("/json/close/{id}"), 200).await;
        app.http("GET", &format!("/json/activate/{id}"), 404).await;
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn cdp_discovery_and_page_commands() {
    timeout(Duration::from_secs(10), async {
        let app = Fixture::new();
        let info: Value =
            serde_json::from_str(&app.http("GET", "/json/version", 200).await).unwrap();
        let mut browser = app.ws(info["webSocketDebuggerUrl"].as_str().unwrap()).await;
        let version = browser.call("Browser.getVersion", json!({})).await;
        assert_eq!(version["protocolVersion"], info["Protocol-Version"]);
        let pages: Value = serde_json::from_str(&app.http("GET", "/json/list", 200).await).unwrap();
        let mut page = app
            .ws(pages[0]["webSocketDebuggerUrl"].as_str().unwrap())
            .await;
        page.call("Page.enable", json!({})).await;
        page.call("LP.configureCDP", json!({"obeyRobots":true}))
            .await;
        let nav = page
            .call(
                "Page.navigate",
                json!({"url":"data:text/html,<title>Ready</title><p>content</p>"}),
            )
            .await;
        assert!(nav["errorText"].is_null(), "{nav}");
        page.call("LP.waitUntil", json!({"until":"load"})).await;
        let title = page
            .call(
                "Runtime.evaluate",
                json!({"expression":"document.title","returnByValue":true}),
            )
            .await;
        assert_eq!(title["result"]["value"], "Ready");
        let dump = page.call("LP.dump", json!({"format":"text"})).await;
        assert_eq!(dump["content"].as_str().unwrap().trim(), "content");
        page.socket.close(None).await.unwrap();
        browser.socket.close(None).await.unwrap();
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn bidi_session_navigation_and_script() {
    timeout(Duration::from_secs(10), async {
        let app = Fixture::new();
        let mut client = app.ws("ws://localhost/session").await;
        let session = client.call("session.new", json!({"capabilities":{}})).await;
        assert!(session["sessionId"].is_string(), "{session}");
        let tree = client.call("browsingContext.getTree", json!({})).await;
        let ctx = &tree["contexts"][0]["context"];
        assert!(ctx.is_string(), "{tree}");
        client.call("browsingContext.navigate", json!({"context":ctx,"url":"data:text/html,<p>hello</p>","wait":"complete"})).await;
        let result = client.call("script.evaluate", json!({
            "target":{"context":ctx}, "expression":"document.querySelector('p').textContent", "awaitPromise":true
        })).await;
        assert_eq!(result["result"]["value"], "hello", "{result}");
        client.call("session.end", json!({})).await;
        client.socket.close(None).await.unwrap();
    }).await.unwrap();
}
