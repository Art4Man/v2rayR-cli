use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::time::Duration;
use tokio::net::TcpSocket;

/// Whether something accepts connections at this address. This one is not closed but reset:
/// Windows has 16384 ports for the connections of all programs, and keeps each for two minutes
/// after its connection was closed. A test of many servers could use up all of them.
pub fn accepts(address: &SocketAddr, timeout: Duration) -> bool {
    let connection = TcpStream::connect_timeout(address, timeout);
    if let Ok(stream) = &connection {
        let _ = socket2::SockRef::from(stream).set_linger(Some(Duration::ZERO));
    }
    connection.is_ok()
}

/// The same for a port of this computer, where an answer takes no time.
pub fn accepts_locally(port: u16) -> bool {
    let address = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    accepts(&address, Duration::from_millis(200))
}

/// Whether nothing on this computer uses the port, for a listener on 127.0.0.1.
pub fn is_unused(port: u16) -> bool {
    // Windows and macOS allow one next to a program that listens on all addresses. It would get
    // the local connections of that program
    let everywhere = SocketAddr::from((Ipv4Addr::UNSPECIFIED, port));
    TcpSocket::new_v4().is_ok_and(|socket| socket.bind(everywhere).is_ok())
        && TcpListener::bind((Ipv4Addr::LOCALHOST, port)).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_programs_on_one_or_all_addresses() {
        for address in [Ipv4Addr::LOCALHOST, Ipv4Addr::UNSPECIFIED] {
            // Bound is enough: a firewall may ask about programs that listen on all addresses
            let program = TcpSocket::new_v4().unwrap();
            program.bind(SocketAddr::from((address, 0))).unwrap();
            let port = program.local_addr().unwrap().port();
            assert!(!is_unused(port), "{address}");
        }
    }

    #[test]
    fn a_check_resets_its_connection() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        assert!(accepts(&address, Duration::from_secs(5)));
        // Some systems do not even report a connection that was reset before it is accepted
        if let Ok((mut stream, _)) = listener.accept() {
            let read = std::io::Read::read(&mut stream, &mut [0; 1]);
            assert!(read.is_err(), "{read:?}");
        }
    }
}
