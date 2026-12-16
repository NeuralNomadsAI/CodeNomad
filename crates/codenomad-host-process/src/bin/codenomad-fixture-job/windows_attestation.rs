//! Read-only socket proofs for the Windows fixture HTTP relay.
use std::io::{self, BufRead, Write};
use windows_sys::Win32::{
    Foundation::{ERROR_INSUFFICIENT_BUFFER, NO_ERROR},
    NetworkManagement::IpHelper::{
        GetExtendedTcpTable, MIB_TCP_STATE_ESTAB, MIB_TCP_STATE_LISTEN, MIB_TCPROW_OWNER_PID,
        MIB_TCPTABLE_OWNER_PID, TCP_TABLE_OWNER_PID_ALL,
    },
};

const LOOPBACK: u32 = u32::from_ne_bytes([127, 0, 0, 1]);
const AF_INET: u32 = 2;

fn socket_owner(buffer: &mut Vec<u32>, port: u16, peer: u16) -> io::Result<Option<u32>> {
    let rows: &[MIB_TCPROW_OWNER_PID] = loop {
        let mut size = size_of_val(buffer.as_slice()) as u32;
        // SAFETY: the aligned writable buffer holds `size` bytes for this IPv4 owner table.
        let status = unsafe {
            GetExtendedTcpTable(
                buffer.as_mut_ptr().cast(),
                &mut size,
                0,
                AF_INET,
                TCP_TABLE_OWNER_PID_ALL,
                0,
            )
        };
        match status {
            NO_ERROR => {
                let offset = std::mem::offset_of!(MIB_TCPTABLE_OWNER_PID, table);
                let count = buffer[0] as usize;
                let capacity = size_of_val(buffer.as_slice()).saturating_sub(offset)
                    / size_of::<MIB_TCPROW_OWNER_PID>();
                if count > capacity {
                    return Err(io::Error::other("Invalid Windows TCP owner table"));
                }
                // SAFETY: the kernel placed `count` initialized rows after the header.
                // Each row contains only u32 fields and the row range fits the buffer.
                break unsafe {
                    std::slice::from_raw_parts(buffer.as_ptr().byte_add(offset).cast(), count)
                };
            }
            ERROR_INSUFFICIENT_BUFFER
                if size as usize > size_of_val(buffer.as_slice()) && size <= 8 * 1024 * 1024 =>
            {
                buffer.resize((size as usize).div_ceil(size_of::<u32>()), 0);
            }
            status => return Err(io::Error::from_raw_os_error(status as i32)),
        }
    };
    let mut owner = None;
    for row in rows {
        if row.dwLocalAddr != LOOPBACK || u16::from_be(row.dwLocalPort as u16) != port {
            continue;
        }
        let matches = if peer == 0 {
            row.dwState == MIB_TCP_STATE_LISTEN as u32
        } else {
            row.dwState == MIB_TCP_STATE_ESTAB as u32
                && row.dwRemoteAddr == LOOPBACK
                && u16::from_be(row.dwRemotePort as u16) == peer
        };
        if matches {
            if owner.is_some_and(|pid| pid != row.dwOwningPid) {
                return Ok(None);
            }
            owner = Some(row.dwOwningPid);
        }
    }
    Ok(owner.filter(|&pid| pid != 0))
}

pub(super) fn run() -> io::Result<i32> {
    let mut output = io::BufWriter::new(io::stdout().lock());
    let mut buffer = vec![0; 32 * 1024];
    for line in io::stdin().lock().lines() {
        fn invalid() -> io::Error {
            io::Error::other("Invalid fixture socket attestation request")
        }
        let line = line?;
        let mut fields = line.split_whitespace();
        match (fields.next(), fields.next(), fields.next(), fields.next()) {
            (Some("pid"), Some(pid), None, None) => {
                super::probe_windows_pid(pid.parse().map_err(|_| invalid())?, &mut output)?;
            }
            (Some("tcp"), Some(port), Some(peer), None) => {
                let port = port.parse().map_err(|_| invalid())?;
                let peer = peer.parse().map_err(|_| invalid())?;
                let owner = socket_owner(&mut buffer, port, peer)?.unwrap_or(0);
                writeln!(output, "{owner}")?;
            }
            _ => return Err(invalid()),
        }
        output.flush()?;
    }
    Ok(0)
}
