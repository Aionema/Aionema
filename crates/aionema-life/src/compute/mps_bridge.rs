//! Docker Desktop's Linux guest has no Metal device. This transport carries
//! bounded FP32 matrix products to the native macOS process, never chat text,
//! model paths, shell commands or API credentials. Both peers verify a private CA.
#[cfg(target_os = "linux")]
use super::GpuError;
use rustls::{
    RootCertStore,
    pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject},
};
use std::{
    io::{self, Read, Write},
    net::TcpStream,
    path::Path,
    sync::Arc,
    time::Duration,
};

const MAGIC: &[u8; 4] = b"AM01";
const DEFAULT_PORT: u16 = 17878;

fn port() -> io::Result<u16> {
    match std::env::var("AIONEMA_MPS_PORT") {
        Ok(s) => s
            .parse()
            .ok()
            .filter(|p| *p != 0)
            .ok_or_else(|| io::Error::other("invalid MPS port")),
        Err(_) => Ok(DEFAULT_PORT),
    }
}

fn identity(
    dir: &Path,
) -> io::Result<(
    RootCertStore,
    CertificateDer<'static>,
    PrivateKeyDer<'static>,
)> {
    let mut roots = RootCertStore::empty();
    let ca = CertificateDer::from_pem_file(dir.join("ca.pem")).map_err(io::Error::other)?;
    roots.add(ca).map_err(io::Error::other)?;
    let cert = CertificateDer::from_pem_file(dir.join("cert.pem")).map_err(io::Error::other)?;
    let key = PrivateKeyDer::from_pem_file(dir.join("key.pem")).map_err(io::Error::other)?;
    Ok((roots, cert, key))
}

fn configure(socket: &TcpStream) -> io::Result<()> {
    let wait = Some(Duration::from_secs(15));
    socket.set_nodelay(true)?;
    socket.set_read_timeout(wait)?;
    socket.set_write_timeout(wait)
}

#[cfg(target_os = "macos")]
fn serve_connection(
    socket: TcpStream,
    config: Arc<rustls::ServerConfig>,
    device: &str,
) -> io::Result<()> {
    configure(&socket)?;
    let conn = rustls::ServerConnection::new(config).map_err(io::Error::other)?;
    let mut tls = rustls::StreamOwned::new(conn, socket);
    let device = device.as_bytes();
    if device.len() > 512 {
        return Err(io::Error::other("invalid device name"));
    }
    tls.write_all(&(device.len() as u16).to_le_bytes())?;
    tls.write_all(device)?;
    tls.flush()?;
    loop {
        let mut header = [0; 16];
        tls.read_exact(&mut header)?;
        if &header[..4] != MAGIC {
            return Err(io::Error::other("incompatible request"));
        }
        let size =
            |offset| u32::from_le_bytes(header[offset..offset + 4].try_into().unwrap()) as usize;
        let (rows, d, n) = (size(4), size(8), size(12));
        let bad = || io::Error::other("invalid matrix dimensions");
        let x = rows.checked_mul(d).ok_or_else(bad)?;
        let w = n.checked_mul(d).ok_or_else(bad)?;
        let len = super::shape(x, w, d, n).map_err(|_| bad())?;
        let mut input = vec![0f32; x];
        let mut weight = vec![0f32; w];
        tls.read_exact(bytemuck::cast_slice_mut(&mut input))?;
        tls.read_exact(bytemuck::cast_slice_mut(&mut weight))?;
        super::validate(&input, &weight, d, n).map_err(|_| bad())?;
        let out =
            super::mps::linear(&input, &weight, d, n).map_err(|e| io::Error::other(e.code()))?;
        if out.len() != len || !out.iter().all(|v| v.is_finite()) {
            return Err(bad());
        }
        tls.write_all(bytemuck::cast_slice(&out))?;
        tls.flush()?;
    }
}

/// Serve Metal matrix products on macOS loopback using the supplied server
/// identity. The Docker guest must present a certificate issued by the same CA.
#[cfg(target_os = "macos")]
pub fn serve_mps(dir: &Path) -> io::Result<()> {
    use std::{
        net::{Ipv4Addr, TcpListener},
        sync::atomic::{AtomicUsize, Ordering},
    };
    let device = super::mps::probe().map_err(|e| io::Error::other(e.code()))?;
    let (roots, cert, key) = identity(dir)?;
    let verifier = rustls::server::WebPkiClientVerifier::builder(Arc::new(roots))
        .build()
        .map_err(io::Error::other)?;
    let config = Arc::new(
        rustls::ServerConfig::builder()
            .with_client_cert_verifier(verifier)
            .with_single_cert(vec![cert], key)
            .map_err(io::Error::other)?,
    );
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port()?))?;
    println!("Aionema MPS · {device} · {}", listener.local_addr()?);
    io::stdout().flush()?;
    let active = Arc::new(AtomicUsize::new(0));
    for socket in listener.incoming() {
        let socket = socket?;
        if active.load(Ordering::Acquire) >= 4 {
            continue;
        }
        active.fetch_add(1, Ordering::AcqRel);
        let count = active.clone();
        let config = config.clone();
        let device = device.clone();
        std::thread::spawn(move || {
            // An invalid frame or failed TLS peer closes only this connection.
            let _ = serve_connection(socket, config, &device);
            count.fetch_sub(1, Ordering::AcqRel);
        });
    }
    Ok(())
}

#[cfg(target_os = "linux")]
mod guest {
    use super::*;
    use std::{net::ToSocketAddrs, sync::Mutex, time::Instant};

    const HOST: &str = "host.docker.internal";
    struct Channel {
        tls: rustls::StreamOwned<rustls::ClientConnection, TcpStream>,
        device: String,
        used: Instant,
    }
    static CHANNEL: Mutex<Option<Channel>> = Mutex::new(None);

    impl Channel {
        fn connect() -> io::Result<Self> {
            let dir = std::env::var_os("AIONEMA_MPS_DIR")
                .ok_or_else(|| io::Error::other("no MPS configuration"))?;
            let (roots, cert, key) = identity(Path::new(&dir))?;
            let config = rustls::ClientConfig::builder()
                .with_root_certificates(roots)
                .with_client_auth_cert(vec![cert], key)
                .map_err(io::Error::other)?;
            let conn = rustls::ClientConnection::new(Arc::new(config), HOST.try_into().unwrap())
                .map_err(io::Error::other)?;
            let socket = (HOST, port()?)
                .to_socket_addrs()?
                .filter(|addr| addr.is_ipv4())
                .find_map(|addr| TcpStream::connect_timeout(&addr, Duration::from_secs(2)).ok())
                .ok_or_else(|| io::Error::other("Mac bridge unavailable"))?;
            configure(&socket)?;
            let mut tls = rustls::StreamOwned::new(conn, socket);
            let mut len = [0; 2];
            tls.read_exact(&mut len)?;
            let len = u16::from_le_bytes(len);
            if !(1..=512).contains(&len) {
                return Err(io::Error::other("invalid device"));
            }
            let mut name = vec![0; len as usize];
            tls.read_exact(&mut name)?;
            let device = String::from_utf8(name).map_err(io::Error::other)?;
            let mut link = Self {
                tls,
                device,
                used: Instant::now(),
            };
            // Verify orientation and row stride before submitting model tensors.
            let out = link.multiply(
                &[1., 2., -1., -2., 0., 3.],
                &[1., 3., -2., 2., -1., 1.],
                3,
                2,
            )?;
            if out != [9., -1., -8., -1.] {
                return Err(io::Error::other("MPS verification failed"));
            }
            Ok(link)
        }

        fn multiply(
            &mut self,
            input: &[f32],
            weight: &[f32],
            d: usize,
            n: usize,
        ) -> io::Result<Vec<f32>> {
            let rows = input.len() / d;
            let mut header = [0; 16];
            header[..4].copy_from_slice(MAGIC);
            for (dest, dim) in header[4..].chunks_exact_mut(4).zip([rows, d, n]) {
                dest.copy_from_slice(&(dim as u32).to_le_bytes());
            }
            self.tls.write_all(&header)?;
            self.tls.write_all(bytemuck::cast_slice(input))?;
            self.tls.write_all(bytemuck::cast_slice(weight))?;
            self.tls.flush()?;
            let mut result = vec![0f32; rows * n];
            self.tls.read_exact(bytemuck::cast_slice_mut(&mut result))?;
            self.used = Instant::now();
            Ok(result)
        }
    }

    pub(in super::super) fn probe() -> Result<String, GpuError> {
        let mut slot = CHANNEL.lock().map_err(|_| GpuError::Initialization)?;
        *slot = None;
        let channel = Channel::connect().map_err(|_| GpuError::RuntimeUnavailable)?;
        let name = format!("{} · Mac host", channel.device);
        *slot = Some(channel);
        Ok(name)
    }

    pub(in super::super) fn linear(
        input: &[f32],
        weight: &[f32],
        d: usize,
        n: usize,
    ) -> Result<Vec<f32>, GpuError> {
        let mut slot = CHANNEL.lock().map_err(|_| GpuError::Initialization)?;
        let mut link = match slot.take() {
            Some(link) if link.used.elapsed() < Duration::from_secs(10) => link,
            _ => Channel::connect().map_err(|_| GpuError::RuntimeUnavailable)?,
        };
        let product = link
            .multiply(input, weight, d, n)
            .map_err(|_| GpuError::Execution)?;
        *slot = Some(link);
        Ok(product)
    }
}
#[cfg(target_os = "linux")]
pub(super) use guest::{linear, probe};
