//! A fake SOCKS server. Records the destination and rejects it; never forwards traffic.
use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, TcpListener};
use std::sync::mpsc::{self, Receiver};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

pub fn reject() -> (String, Receiver<(String, u16)>, JoinHandle<()>) {
    serve(None)
}

pub fn reply(response: Vec<u8>) -> (String, Receiver<(String, u16)>, JoinHandle<()>) {
    serve(Some(response))
}

fn serve(response: Option<Vec<u8>>) -> (String, Receiver<(String, u16)>, JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let proxy = format!("socks5h://{}", listener.local_addr().unwrap());
    let (tx, rx) = mpsc::channel();
    let server = std::thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut socket = loop {
            match listener.accept() {
                Ok((socket, _)) => break socket,
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    assert!(Instant::now() < deadline, "no SOCKS connection");
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(error) => panic!("SOCKS accept failed: {error}"),
            }
        };
        socket
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        socket
            .set_write_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut header = [0; 2];
        socket.read_exact(&mut header).unwrap();
        assert_eq!(header[0], 5);
        let mut methods = vec![0; header[1] as usize];
        socket.read_exact(&mut methods).unwrap();
        socket.write_all(&[5, 0]).unwrap();
        let mut request = [0; 4];
        socket.read_exact(&mut request).unwrap();
        assert_eq!(&request[..3], &[5, 1, 0]);
        let host = match request[3] {
            1 => {
                let mut ip = [0; 4];
                socket.read_exact(&mut ip).unwrap();
                IpAddr::V4(Ipv4Addr::from(ip)).to_string()
            }
            4 => {
                let mut ip = [0; 16];
                socket.read_exact(&mut ip).unwrap();
                IpAddr::V6(Ipv6Addr::from(ip)).to_string()
            }
            3 => {
                let mut size = [0; 1];
                socket.read_exact(&mut size).unwrap();
                let mut host = vec![0; size[0] as usize];
                socket.read_exact(&mut host).unwrap();
                String::from_utf8(host).unwrap()
            }
            kind => panic!("unexpected SOCKS address type: {kind}"),
        };
        let mut port = [0; 2];
        socket.read_exact(&mut port).unwrap();
        tx.send((host, u16::from_be_bytes(port))).unwrap();
        if let Some(response) = response {
            socket.write_all(&[5, 0, 0, 1, 0, 0, 0, 0, 0, 0]).unwrap();
            let mut request = Vec::new();
            while !request.ends_with(b"\r\n\r\n") {
                assert!(request.len() < 8192);
                let mut byte = [0];
                socket.read_exact(&mut byte).unwrap();
                request.push(byte[0]);
            }
            assert!(request.starts_with(b"GET "));
            socket.write_all(&response).unwrap();
        } else {
            socket.write_all(&[5, 5, 0, 1, 0, 0, 0, 0, 0, 0]).unwrap();
        }
    });
    (proxy, rx, server)
}
