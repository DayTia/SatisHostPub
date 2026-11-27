use super::{Binding, Protocol};
use anyhow::{Result, ensure};
use std::net::{Ipv4Addr, Ipv6Addr};
use windows_sys::Win32::NetworkManagement::IpHelper::{
    GetExtendedTcpTable, GetExtendedUdpTable, GetIpAddrTable, GetIpForwardTable,
    MIB_IPADDR_DELETED, MIB_IPADDR_DISCONNECTED, MIB_IPADDRROW_XP, MIB_IPFORWARDROW,
    MIB_TCP6ROW_OWNER_PID, MIB_TCPROW_OWNER_PID, MIB_UDP6ROW_OWNER_PID, MIB_UDPROW_OWNER_PID,
    TCP_TABLE_OWNER_PID_LISTENER, UDP_TABLE_OWNER_PID,
};
use windows_sys::Win32::Networking::WinSock::{AF_INET, AF_INET6};

fn rows<T: Copy>(get: impl Fn(*mut std::ffi::c_void, *mut u32) -> u32) -> Result<Vec<T>> {
    let mut size = 0;
    get(std::ptr::null_mut(), &mut size);
    for _ in 0..3 {
        ensure!(
            (4..=64 * 1024 * 1024).contains(&size),
            "Unexpected Windows network table size"
        );
        // All listed MIB rows have DWORD alignment at most and follow a DWORD count.
        let mut buffer = vec![0u32; (size as usize).div_ceil(4)];
        let code = get(buffer.as_mut_ptr().cast(), &mut size);
        if code == 122 {
            continue;
        } // ERROR_INSUFFICIENT_BUFFER
        ensure!(code == 0, "Read Windows network table (error {code})");
        let count = buffer[0] as usize;
        ensure!(
            count <= (buffer.len() * 4 - 4) / std::mem::size_of::<T>(),
            "Invalid Windows network table row count"
        );
        let rows = unsafe { std::slice::from_raw_parts(buffer.as_ptr().add(1).cast::<T>(), count) };
        return Ok(rows.to_vec());
    }
    anyhow::bail!("The Windows network table changed during inspection")
}

fn address_rows() -> Result<Vec<MIB_IPADDRROW_XP>> {
    let rows =
        rows::<MIB_IPADDRROW_XP>(|data, size| unsafe { GetIpAddrTable(data.cast(), size, 0) })?;
    Ok(rows
        .into_iter()
        .filter(|row| u32::from(row.wType) & (MIB_IPADDR_DELETED | MIB_IPADDR_DISCONNECTED) == 0)
        .collect())
}

pub fn local_ipv4() -> Result<Vec<Ipv4Addr>> {
    let mut addresses = address_rows()?
        .into_iter()
        .map(|row| Ipv4Addr::from(row.dwAddr.to_ne_bytes()))
        .filter(|ip| {
            !ip.is_unspecified() && !ip.is_loopback() && !ip.is_multicast() && !ip.is_broadcast()
        })
        .collect::<Vec<_>>();
    addresses.sort_unstable();
    addresses.dedup();
    Ok(addresses)
}

/// Select a local IPv4 and next hop on the same subnet from Windows' default
/// routes. No packet leaves the PC while choosing the route.
pub fn gateway_route(preferred: Option<Ipv4Addr>) -> Result<(Ipv4Addr, Ipv4Addr)> {
    let mut candidates = Vec::new();
    let interfaces = address_rows()?;
    for route in
        rows::<MIB_IPFORWARDROW>(|data, size| unsafe { GetIpForwardTable(data.cast(), size, 0) })?
    {
        if route.dwForwardDest != 0 || route.dwForwardMask != 0 {
            continue;
        }
        let gateway = Ipv4Addr::from(route.dwForwardNextHop.to_ne_bytes());
        if !(gateway.is_private() || gateway.is_link_local()) {
            continue;
        }
        for interface in interfaces
            .iter()
            .filter(|row| row.dwIndex == route.dwForwardIfIndex)
        {
            let ip = Ipv4Addr::from(interface.dwAddr.to_ne_bytes());
            if ip == gateway
                || preferred.is_some_and(|expected| expected != ip)
                || interface.dwMask == 0
                || (route.dwForwardNextHop & interface.dwMask)
                    != (interface.dwAddr & interface.dwMask)
            {
                continue;
            }
            candidates.push((route.dwForwardMetric1, ip, gateway));
        }
    }
    candidates.sort_unstable();
    candidates.dedup();
    let &(metric, local, gateway) = candidates
        .first()
        .ok_or_else(|| anyhow::anyhow!("No matching private IPv4 default router was found"))?;
    ensure!(
        candidates
            .get(1)
            .is_none_or(|candidate| candidate.0 != metric),
        "Several network adapters lead to a router. Choose a manual IPv4 adapter in player access settings first."
    );
    Ok((local, gateway))
}

pub fn bindings() -> Result<Vec<Binding>> {
    let mut result = Vec::new();
    let tcp = |family: u16, data, size| unsafe {
        GetExtendedTcpTable(
            data,
            size,
            0,
            family.into(),
            TCP_TABLE_OWNER_PID_LISTENER,
            0,
        )
    };
    let udp = |family: u16, data, size| unsafe {
        GetExtendedUdpTable(data, size, 0, family.into(), UDP_TABLE_OWNER_PID, 0)
    };
    for row in rows::<MIB_TCPROW_OWNER_PID>(|p, s| tcp(AF_INET, p, s))? {
        result.push(Binding {
            protocol: Protocol::Tcp,
            address: Ipv4Addr::from(row.dwLocalAddr.to_ne_bytes()).into(),
            port: u16::from_be(row.dwLocalPort as u16),
            pid: row.dwOwningPid,
        });
    }
    for row in rows::<MIB_TCP6ROW_OWNER_PID>(|p, s| tcp(AF_INET6, p, s))? {
        result.push(Binding {
            protocol: Protocol::Tcp,
            address: Ipv6Addr::from(row.ucLocalAddr).into(),
            port: u16::from_be(row.dwLocalPort as u16),
            pid: row.dwOwningPid,
        });
    }
    for row in rows::<MIB_UDPROW_OWNER_PID>(|p, s| udp(AF_INET, p, s))? {
        result.push(Binding {
            protocol: Protocol::Udp,
            address: Ipv4Addr::from(row.dwLocalAddr.to_ne_bytes()).into(),
            port: u16::from_be(row.dwLocalPort as u16),
            pid: row.dwOwningPid,
        });
    }
    for row in rows::<MIB_UDP6ROW_OWNER_PID>(|p, s| udp(AF_INET6, p, s))? {
        result.push(Binding {
            protocol: Protocol::Udp,
            address: Ipv6Addr::from(row.ucLocalAddr).into(),
            port: u16::from_be(row.dwLocalPort as u16),
            pid: row.dwOwningPid,
        });
    }
    result.sort_unstable();
    result.dedup();
    Ok(result)
}
