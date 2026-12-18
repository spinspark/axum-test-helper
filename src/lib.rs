use axum::{extract::Request, response::Response, serve};
use bytes::Bytes;
use futures_core::future::BoxFuture;
use http::header::{HeaderName, HeaderValue};
use std::ops::Deref;
use std::{convert::Infallible, future::IntoFuture, net::SocketAddr};
use tokio::net::TcpListener;
use tower::make::Shared;
use tower_service::Service;

/// Binds a TCP listener on a random port and spawns `svc` onto the current Tokio runtime.
///
/// The server runs in a detached background task until the runtime shuts down.
///
/// # Panics
///
/// Panics if binding to `127.0.0.1:0` fails, if called outside of a Tokio runtime,
/// or if the server encounters a fatal I/O error.
#[track_caller]
pub(crate) fn spawn_service<S>(svc: S) -> SocketAddr
where
    S: Service<Request, Response = Response, Error = Infallible> + Clone + Send + 'static,
    S::Future: Send,
{
    let std_listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    std_listener.set_nonblocking(true).unwrap();
    let listener = TcpListener::from_std(std_listener).unwrap();

    let addr = listener.local_addr().unwrap();

    tokio::spawn(async move {
        serve(listener, Shared::new(svc))
            .await
            .expect("server error");
    });

    addr
}

/// An HTTP test client backed by a [`Service`].
///
/// `TestClient` spawns the service on a random port on localhost in a background task and
/// sends requests to it using an internal [`reqwest::Client`].
///
/// - Request paths are resolved relative to the server root (e.g., `"/users"`).
/// - Automatic redirects are disabled so `3xx` responses can be inspected directly.
///
/// # Examples
///
/// ```
/// use axum::{routing::get, Router};
/// # use axum_test_helper::TestClient;
///
/// # #[tokio::main(flavor = "current_thread")]
/// # async fn main() {
/// let app = Router::new().route("/hello", get(|| async { "world" }));
/// let client = TestClient::new(app);
///
/// let res = client.get("/hello").await;
/// assert_eq!(res.status(), 200);
/// assert_eq!(res.text().await, "world");
/// # }
/// ```
pub struct TestClient {
    client: reqwest::Client,
    addr: SocketAddr,
}

impl TestClient {
    /// Creates a new `TestClient` that spawns `svc` on a random port.
    ///
    /// # Panics
    ///
    /// Panics if called outside of a Tokio runtime, if the local server fails to
    /// bind, or if the HTTP client cannot be built.
    #[track_caller]
    pub fn new<S>(svc: S) -> Self
    where
        S: Service<Request, Response = Response, Error = Infallible> + Clone + Send + 'static,
        S::Future: Send,
    {
        let addr = spawn_service(svc);

        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap();

        Self { client, addr }
    }

    /// Starts building a `GET` request for `url`.
    ///
    /// `url` should be a path relative to the server root (e.g., `"/users"`).
    pub fn get(&self, url: &str) -> RequestBuilder {
        RequestBuilder {
            builder: self.client.get(format!("http://{}{url}", self.addr)),
        }
    }

    /// Starts building a `HEAD` request for `url`.
    ///
    /// `url` should be a path relative to the server root (e.g., `"/users"`).
    pub fn head(&self, url: &str) -> RequestBuilder {
        RequestBuilder {
            builder: self.client.head(format!("http://{}{url}", self.addr)),
        }
    }

    /// Starts building a `POST` request for `url`.
    ///
    /// `url` should be a path relative to the server root (e.g., `"/users"`).
    pub fn post(&self, url: &str) -> RequestBuilder {
        RequestBuilder {
            builder: self.client.post(format!("http://{}{url}", self.addr)),
        }
    }

    /// Starts building a `PUT` request for `url`.
    ///
    /// `url` should be a path relative to the server root (e.g., `"/users/1"`).
    pub fn put(&self, url: &str) -> RequestBuilder {
        RequestBuilder {
            builder: self.client.put(format!("http://{}{url}", self.addr)),
        }
    }

    /// Starts building a `DELETE` request for `url`.
    ///
    /// `url` should be a path relative to the server root (e.g., `"/users/1"`).
    pub fn delete(&self, url: &str) -> RequestBuilder {
        RequestBuilder {
            builder: self.client.delete(format!("http://{}{url}", self.addr)),
        }
    }

    /// Starts building a `PATCH` request for `url`.
    ///
    /// `url` should be a path relative to the server root (e.g., `"/users/1"`).
    pub fn patch(&self, url: &str) -> RequestBuilder {
        RequestBuilder {
            builder: self.client.patch(format!("http://{}{url}", self.addr)),
        }
    }

    /// Returns the local port the test server is listening on.
    #[must_use]
    pub const fn server_port(&self) -> u16 {
        self.addr.port()
    }
}

/// A builder for configuring and sending a test HTTP request.
///
/// - Created by HTTP methods on [`TestClient`], such as [`TestClient::get`] and
///   [`TestClient::post`].
/// - Implements [`IntoFuture`], allowing the builder to be `.await`ed directly to yield a
///   [`TestResponse`].
///
/// # Examples
///
/// ```
/// use axum::{http::StatusCode, routing::post, Json, Router};
/// use serde::{Deserialize, Serialize};
/// # use axum_test_helper::TestClient;
///
/// #[derive(Serialize, Deserialize)]
/// struct CreateUser {
///     username: String,
/// }
///
/// # #[tokio::main(flavor = "current_thread")]
/// # async fn main() {
/// let app = Router::new().route(
///     "/users",
///     post(|Json(user): Json<CreateUser>| async move { (StatusCode::CREATED, Json(user)) }),
/// );
/// let client = TestClient::new(app);
///
/// let res = client
///     .post("/users")
///     .header("authorization", "Bearer token")
///     .json(&CreateUser {
///         username: "alice".into(),
///     })
///     .await;
///
/// assert_eq!(res.status(), StatusCode::CREATED);
/// # }
/// ```
#[must_use]
pub struct RequestBuilder {
    builder: reqwest::RequestBuilder,
}

impl RequestBuilder {
    /// Sets the raw request body.
    pub fn body(mut self, body: impl Into<reqwest::Body>) -> Self {
        self.builder = self.builder.body(body);
        self
    }

    /// Serializes `json` as the request body and sets `Content-Type: application/json`.
    pub fn json<T>(mut self, json: &T) -> Self
    where
        T: serde_core::Serialize,
    {
        self.builder = self.builder.json(json);
        self
    }

    /// Adds a header to the request.
    pub fn header<K, V>(mut self, key: K, value: V) -> Self
    where
        HeaderName: TryFrom<K>,
        <HeaderName as TryFrom<K>>::Error: Into<http::Error>,
        HeaderValue: TryFrom<V>,
        <HeaderValue as TryFrom<V>>::Error: Into<http::Error>,
    {
        self.builder = self.builder.header(key, value);
        self
    }

    /// Sets a `multipart/form-data` body on the request.
    pub fn multipart(mut self, form: reqwest::multipart::Form) -> Self {
        self.builder = self.builder.multipart(form);
        self
    }
}

impl IntoFuture for RequestBuilder {
    type Output = TestResponse;
    type IntoFuture = BoxFuture<'static, Self::Output>;

    fn into_future(self) -> Self::IntoFuture {
        Box::pin(async {
            TestResponse {
                response: self.builder.send().await.unwrap(),
            }
        })
    }
}

/// An HTTP response returned by a [`TestClient`] request.
///
/// Dereferences to [`reqwest::Response`] for status and header inspection, while
/// providing panicking helpers for reading the response body.
#[derive(Debug)]
pub struct TestResponse {
    response: reqwest::Response,
}

impl Deref for TestResponse {
    type Target = reqwest::Response;

    fn deref(&self) -> &Self::Target {
        &self.response
    }
}

impl TestResponse {
    /// Consumes the response and returns the full body as [`Bytes`].
    ///
    /// # Panics
    ///
    /// Panics if an I/O or HTTP stream error occurs while reading the response body.
    pub async fn bytes(self) -> Bytes {
        self.response.bytes().await.unwrap()
    }

    /// Consumes the response and decodes the body as a [`String`].
    ///
    /// # Panics
    ///
    /// Panics if an I/O or HTTP stream error occurs while reading the response body.
    pub async fn text(self) -> String {
        self.response.text().await.unwrap()
    }

    /// Deserializes the JSON response body into `T`.
    ///
    /// # Panics
    ///
    /// Panics if an I/O or HTTP stream error occurs while reading the body, or if
    /// deserializing the JSON into `T` fails.
    pub async fn json<T>(self) -> T
    where
        T: serde_core::de::DeserializeOwned,
    {
        self.response.json().await.unwrap()
    }

    /// Streams the next chunk of bytes from the response body, returning `None` when the
    /// stream has ended.
    ///
    /// # Panics
    ///
    /// Panics if an I/O or HTTP stream error occurs while reading the next chunk.
    pub async fn chunk(&mut self) -> Option<Bytes> {
        self.response.chunk().await.unwrap()
    }

    /// Streams the next chunk from the response body decoded as a UTF-8 [`String`], returning
    /// `None` when the stream has ended.
    ///
    /// # Panics
    ///
    /// Panics if an I/O or HTTP stream error occurs while reading the next chunk, or if
    /// the chunk is not valid UTF-8.
    pub async fn chunk_text(&mut self) -> Option<String> {
        let chunk = self.chunk().await?;
        Some(String::from_utf8(chunk.to_vec()).unwrap())
    }
}
