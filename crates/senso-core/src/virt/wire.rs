//! USB/IP 1.1.1 wire format (Linux `Documentation/usb/usbip_protocol.rst`).
//!
//! All fields are big endian. A connection starts with one operation
//! (`OP_REQ_DEVLIST` or `OP_REQ_IMPORT`); after a successful import it
//! carries 48-byte URB headers, each followed by its payload.

use std::io::{self, Read};

pub const VERSION: u16 = 0x0111;

pub const OP_REQ_IMPORT: u16 = 0x8003;
pub const OP_REP_IMPORT: u16 = 0x0003;
pub const OP_REQ_DEVLIST: u16 = 0x8005;
pub const OP_REP_DEVLIST: u16 = 0x0005;

pub const ST_OK: u32 = 0;
pub const ST_NA: u32 = 1;

pub const CMD_SUBMIT: u32 = 1;
pub const CMD_UNLINK: u32 = 2;
pub const RET_SUBMIT: u32 = 3;
pub const RET_UNLINK: u32 = 4;

pub const DIR_OUT: u32 = 0;
pub const DIR_IN: u32 = 1;

pub const HEADER: usize = 48;
pub const ISO_DESCRIPTOR: usize = 16;

/// Most isochronous packets accepted in one URB.
const MAX_PACKETS: usize = 1024;

/// Linux errno values the client understands as URB status.
pub const EPIPE: i32 = -32;
pub const ECONNRESET: i32 = -104;

/// Largest transfer accepted from the client. The virtual controller moves
/// at most a few hundred bytes per millisecond.
const MAX_TRANSFER: u32 = 64 * 1024;

/// Identity of the exported device, as sent in `OP_REP_DEVLIST` and
/// `OP_REP_IMPORT`.
pub struct DeviceRecord<'a> {
    pub busid: &'a str,
    pub busnum: u32,
    pub devnum: u32,
    pub speed: u32,
    pub vendor: u16,
    pub product: u16,
    pub bcd_device: u16,
    pub num_interfaces: u8,
}

fn put_str(out: &mut Vec<u8>, s: &str, len: usize) {
    let b = s.as_bytes();
    let n = b.len().min(len - 1);
    out.extend_from_slice(&b[..n]);
    out.resize(out.len() + len - n, 0);
}

/// The 312-byte `usbip_usb_device` record.
pub fn device_record(out: &mut Vec<u8>, d: &DeviceRecord) {
    put_str(out, &format!("/sys/devices/senso/{}", d.busid), 256);
    put_str(out, d.busid, 32);
    out.extend_from_slice(&d.busnum.to_be_bytes());
    out.extend_from_slice(&d.devnum.to_be_bytes());
    out.extend_from_slice(&d.speed.to_be_bytes());
    out.extend_from_slice(&d.vendor.to_be_bytes());
    out.extend_from_slice(&d.product.to_be_bytes());
    out.extend_from_slice(&d.bcd_device.to_be_bytes());
    // Device class, subclass, protocol: defined per interface.
    out.extend_from_slice(&[0, 0, 0]);
    out.push(1); // bConfigurationValue
    out.push(1); // bNumConfigurations
    out.push(d.num_interfaces);
}

/// Operation header: version, code, status.
pub fn op_header(out: &mut Vec<u8>, code: u16, status: u32) {
    out.extend_from_slice(&VERSION.to_be_bytes());
    out.extend_from_slice(&code.to_be_bytes());
    out.extend_from_slice(&status.to_be_bytes());
}

fn be32(b: &[u8], at: usize) -> u32 {
    u32::from_be_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

/// One packet of an isochronous transfer, as the client laid it out in
/// its buffer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IsoPacket {
    pub offset: u32,
    pub length: u32,
}

/// One `CMD_SUBMIT`.
#[derive(Debug)]
pub struct Submit {
    pub seq: u32,
    pub dir: u32,
    pub ep: u32,
    pub length: u32,
    pub setup: [u8; 8],
    /// Payload of an OUT transfer; empty for IN.
    pub data: Vec<u8>,
    /// Packets of an isochronous transfer; empty otherwise.
    pub packets: Vec<IsoPacket>,
}

#[derive(Debug)]
pub enum Command {
    Submit(Submit),
    Unlink { seq: u32, victim: u32 },
}

/// Reads the next command. `Ok(None)` when the client closed the
/// connection.
pub fn read_command(r: &mut impl Read) -> io::Result<Option<Command>> {
    let mut h = [0u8; HEADER];
    match r.read_exact(&mut h) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(e) => return Err(e),
    }
    let seq = be32(&h, 4);
    match be32(&h, 0) {
        CMD_SUBMIT => {
            let dir = be32(&h, 12);
            let ep = be32(&h, 16);
            let length = be32(&h, 24);
            let packets = be32(&h, 32) as i32;
            if length > MAX_TRANSFER {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "transfer too large",
                ));
            }
            let mut setup = [0u8; 8];
            setup.copy_from_slice(&h[40..48]);
            let mut data = Vec::new();
            if dir == DIR_OUT && length > 0 {
                data.resize(length as usize, 0);
                r.read_exact(&mut data)?;
            }
            // Isochronous packet descriptors follow the OUT payload.
            let mut iso = Vec::new();
            if packets > 0 {
                if packets as usize > MAX_PACKETS {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "too many packets",
                    ));
                }
                let mut raw = vec![0u8; packets as usize * ISO_DESCRIPTOR];
                r.read_exact(&mut raw)?;
                for d in raw.as_chunks::<ISO_DESCRIPTOR>().0 {
                    let p = IsoPacket {
                        offset: be32(d, 0),
                        length: be32(d, 4),
                    };
                    if p.offset
                        .checked_add(p.length)
                        .is_none_or(|end| end > length)
                    {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            "packet outside the buffer",
                        ));
                    }
                    iso.push(p);
                }
            }
            Ok(Some(Command::Submit(Submit {
                seq,
                dir,
                ep,
                length,
                setup,
                data,
                packets: iso,
            })))
        }
        CMD_UNLINK => Ok(Some(Command::Unlink {
            seq,
            victim: be32(&h, 20),
        })),
        other => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("unknown USB/IP command {other}"),
        )),
    }
}

/// Writes a `RET_SUBMIT` with `data` (IN payload) into `out`.
pub fn ret_submit(out: &mut Vec<u8>, seq: u32, status: i32, actual: u32, data: &[u8]) {
    out.clear();
    out.extend_from_slice(&RET_SUBMIT.to_be_bytes());
    out.extend_from_slice(&seq.to_be_bytes());
    // devid, direction, ep: zero in replies.
    out.extend_from_slice(&[0u8; 12]);
    out.extend_from_slice(&status.to_be_bytes());
    out.extend_from_slice(&actual.to_be_bytes());
    out.extend_from_slice(&0u32.to_be_bytes()); // start_frame
    out.extend_from_slice(&(-1i32).to_be_bytes()); // number_of_packets: not isochronous
    out.extend_from_slice(&0u32.to_be_bytes()); // error_count
    out.extend_from_slice(&[0u8; 8]);
    out.extend_from_slice(data);
}

/// Writes a `RET_SUBMIT` for an isochronous transfer. `actual` holds the
/// bytes moved by each packet; for IN, `data` is their payload packed
/// without gaps, as the protocol requires.
pub fn ret_submit_iso(
    out: &mut Vec<u8>,
    seq: u32,
    start_frame: u32,
    packets: &[IsoPacket],
    actual: impl Fn(usize) -> u32,
    data: &[u8],
) {
    out.clear();
    out.extend_from_slice(&RET_SUBMIT.to_be_bytes());
    out.extend_from_slice(&seq.to_be_bytes());
    out.extend_from_slice(&[0u8; 12]);
    out.extend_from_slice(&0i32.to_be_bytes()); // status
    let total: u32 = (0..packets.len()).map(&actual).sum();
    out.extend_from_slice(&total.to_be_bytes());
    out.extend_from_slice(&start_frame.to_be_bytes());
    out.extend_from_slice(&(packets.len() as u32).to_be_bytes());
    out.extend_from_slice(&0u32.to_be_bytes()); // error_count
    out.extend_from_slice(&[0u8; 8]);
    out.extend_from_slice(data);
    for (i, p) in packets.iter().enumerate() {
        out.extend_from_slice(&p.offset.to_be_bytes());
        out.extend_from_slice(&p.length.to_be_bytes());
        out.extend_from_slice(&actual(i).to_be_bytes());
        out.extend_from_slice(&0u32.to_be_bytes()); // status
    }
}

/// A `RET_UNLINK`.
pub fn ret_unlink(seq: u32, status: i32) -> [u8; HEADER] {
    let mut b = [0u8; HEADER];
    b[..4].copy_from_slice(&RET_UNLINK.to_be_bytes());
    b[4..8].copy_from_slice(&seq.to_be_bytes());
    b[20..24].copy_from_slice(&status.to_be_bytes());
    b
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn device_record_is_312_bytes() {
        let mut v = Vec::new();
        device_record(
            &mut v,
            &DeviceRecord {
                busid: "1-1",
                busnum: 1,
                devnum: 1,
                speed: 3,
                vendor: 0x054C,
                product: 0x0CE6,
                bcd_device: 0x0100,
                num_interfaces: 1,
            },
        );
        assert_eq!(v.len(), 312);
        assert_eq!(&v[256..259], b"1-1");
        assert_eq!(&v[300..302], &[0x05, 0x4C]);
    }

    fn header(cmd: u32, seq: u32, dir: u32, ep: u32, len: u32) -> Vec<u8> {
        let mut h = vec![0u8; HEADER];
        h[0..4].copy_from_slice(&cmd.to_be_bytes());
        h[4..8].copy_from_slice(&seq.to_be_bytes());
        h[12..16].copy_from_slice(&dir.to_be_bytes());
        h[16..20].copy_from_slice(&ep.to_be_bytes());
        h[24..28].copy_from_slice(&len.to_be_bytes());
        h
    }

    #[test]
    fn out_submit_reads_payload() {
        let mut bytes = header(CMD_SUBMIT, 7, DIR_OUT, 3, 4);
        bytes.extend_from_slice(&[1, 2, 3, 4]);
        bytes.extend(header(CMD_UNLINK, 8, 0, 0, 0));
        bytes[HEADER + 4 + 20..HEADER + 4 + 24].copy_from_slice(&7u32.to_be_bytes());
        let mut r = &bytes[..];
        match read_command(&mut r).unwrap() {
            Some(Command::Submit(s)) => {
                assert_eq!((s.seq, s.ep, s.dir), (7, 3, DIR_OUT));
                assert_eq!(s.data, [1, 2, 3, 4]);
            }
            other => panic!("{other:?}"),
        }
        assert!(matches!(
            read_command(&mut r).unwrap(),
            Some(Command::Unlink { seq: 8, victim: 7 })
        ));
        assert!(read_command(&mut r).unwrap().is_none());
    }

    #[test]
    fn in_submit_has_no_payload() {
        let bytes = header(CMD_SUBMIT, 1, DIR_IN, 4, 64);
        let mut r = &bytes[..];
        match read_command(&mut r).unwrap() {
            Some(Command::Submit(s)) => assert!(s.data.is_empty()),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn iso_out_submit_reads_packets() {
        let mut bytes = header(CMD_SUBMIT, 5, DIR_OUT, 1, 8);
        bytes[32..36].copy_from_slice(&2u32.to_be_bytes());
        bytes.extend_from_slice(&[1, 2, 3, 4, 5, 6, 7, 8]);
        for (off, len) in [(0u32, 4u32), (4, 4)] {
            bytes.extend_from_slice(&off.to_be_bytes());
            bytes.extend_from_slice(&len.to_be_bytes());
            bytes.extend_from_slice(&[0u8; 8]);
        }
        let mut r = &bytes[..];
        match read_command(&mut r).unwrap() {
            Some(Command::Submit(s)) => {
                assert_eq!(s.data, [1, 2, 3, 4, 5, 6, 7, 8]);
                assert_eq!(
                    s.packets,
                    [
                        IsoPacket {
                            offset: 0,
                            length: 4
                        },
                        IsoPacket {
                            offset: 4,
                            length: 4
                        }
                    ]
                );
            }
            other => panic!("{other:?}"),
        }
        assert!(r.is_empty());
    }

    #[test]
    fn iso_packet_outside_buffer_is_rejected() {
        let mut bytes = header(CMD_SUBMIT, 5, DIR_IN, 2, 8);
        bytes[32..36].copy_from_slice(&1u32.to_be_bytes());
        bytes.extend_from_slice(&4u32.to_be_bytes());
        bytes.extend_from_slice(&8u32.to_be_bytes());
        bytes.extend_from_slice(&[0u8; 8]);
        assert!(read_command(&mut &bytes[..]).is_err());
    }

    #[test]
    fn ret_submit_iso_layout() {
        let packets = [
            IsoPacket {
                offset: 0,
                length: 196,
            },
            IsoPacket {
                offset: 196,
                length: 196,
            },
        ];
        let mut out = Vec::new();
        ret_submit_iso(&mut out, 4, 77, &packets, |_| 2, &[9, 9, 9, 9]);
        assert_eq!(out.len(), HEADER + 4 + 2 * ISO_DESCRIPTOR);
        assert_eq!(be32(&out, 24), 4); // actual_length
        assert_eq!(be32(&out, 28), 77); // start_frame
        assert_eq!(be32(&out, 32), 2); // number_of_packets
        let d = &out[HEADER + 4 + ISO_DESCRIPTOR..];
        assert_eq!((be32(d, 0), be32(d, 4), be32(d, 8)), (196, 196, 2));
    }

    #[test]
    fn ret_submit_layout() {
        let mut out = Vec::new();
        ret_submit(&mut out, 9, 0, 2, &[0xAA, 0xBB]);
        assert_eq!(out.len(), HEADER + 2);
        assert_eq!(be32(&out, 0), RET_SUBMIT);
        assert_eq!(be32(&out, 4), 9);
        assert_eq!(be32(&out, 24), 2);
        assert_eq!(&out[HEADER..], &[0xAA, 0xBB]);
    }
}
