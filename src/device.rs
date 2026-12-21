use std::time::{Duration, Instant};

use hidapi::{HidApi, HidDevice};
use nusb::{
    Endpoint, MaybeFuture,
    transfer::{Buffer, Bulk, Out},
};

const VID: u16 = 0x1e71;
const PID: u16 = 0x3008;
const PACKET: usize = 512;
const SLOTS: usize = 16;
const MEMORY_KIB: u16 = 24_320;
const HEADER: usize = 20;
pub(crate) const MAX_IMAGE_BYTES: usize = MEMORY_KIB as usize * 1024 - HEADER;
const TIMEOUT: Duration = Duration::from_secs(1);
const CHANGED: &str = "LCD memory changed unexpectedly. Reconnect before sending again.";

type Report = [u8; 64];
type Table = [Option<Bucket>; SLOTS];

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Info {
    pub brightness: u8,
    pub turns: u8,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Status {
    pub liquid: f32,
    pub pump: u16,
    pub fan: u16,
}

pub struct Device {
    hid: HidDevice,
    bulk: Option<BulkOut>,
    slots: Slots,
}

impl Device {
    pub fn open() -> Result<Self, String> {
        if !crate::LCD_ENABLED {
            return Err("USB access is disabled in this build.".into());
        }
        let mut devices = nusb::list_devices()
            .wait()
            .map_err(|e| format!("Could not enumerate USB devices: {e}"))?
            .filter(|d| d.vendor_id() == VID && d.product_id() == PID);
        let usb = devices.next().ok_or("Kraken Z not found (1e71:3008).")?;
        if devices.next().is_some() {
            return Err("Multiple Kraken Z devices found. Connect only one.".into());
        }

        let api = HidApi::new().map_err(hid_error)?;
        let mut controls = api
            .device_list()
            .filter(|d| d.vendor_id() == VID && d.product_id() == PID && d.interface_number() == 1);
        let control = controls
            .next()
            .ok_or("Kraken Z HID interface MI_01 not found.")?;
        if controls.next().is_some() {
            return Err("Multiple Kraken Z HID interfaces found.".into());
        }
        let hid = control.open_device(&api).map_err(hid_error)?;

        // nusb resolves the composite MI_00 child via its registered WinUSB GUID.
        // Keeping its endpoint alive holds the interface for this session.
        let device = usb
            .open()
            .wait()
            .map_err(|e| format!("Could not open Kraken Z: {e}"))?;
        let interface = device
            .claim_interface(0)
            .wait()
            .map_err(|e| format!("Could not open the Kraken Z LCD (WinUSB MI_00): {e}"))?;
        let endpoint = interface
            .endpoint::<Bulk, Out>(0x02)
            .map_err(|e| format!("Could not open the LCD endpoint: {e}"))?;
        if endpoint.max_packet_size() != PACKET {
            return Err("Unexpected USB packet size for Kraken Z.".into());
        }
        Ok(Self {
            hid,
            bulk: Some(BulkOut {
                free: (0..8).map(|_| endpoint.allocate(PACKET)).collect(),
                endpoint,
            }),
            slots: Slots::default(),
        })
    }

    pub fn info(&mut self) -> Result<Info, String> {
        parse_info(&self.request(&[0x30, 1])?)
    }

    pub fn status(&mut self) -> Result<Status, String> {
        parse_status(&self.request(&[0x74, 1])?)
    }

    pub fn configure(&mut self, brightness: u8, turns: u8) -> Result<(), String> {
        if brightness > 100 || turns > 3 {
            return Err("Invalid LCD brightness or rotation.".into());
        }
        let settings = Info { brightness, turns };
        if self.info()? == settings {
            return Ok(());
        }
        // 30 02 has no ACK on the Z. Confirm both fields by reading them back.
        self.send(&[0x30, 2, 1, brightness, 0, 0, 1, turns])?;
        std::thread::sleep(Duration::from_millis(100));
        if self.info()? != settings {
            return Err("Kraken Z did not apply the LCD brightness or rotation.".into());
        }
        Ok(())
    }

    pub fn liquid_mode(&mut self) -> Result<(), String> {
        self.ack(&[0x38, 1, 2, 0])?;
        self.slots.active = None;
        Ok(())
    }

    pub fn upload(&mut self, gif: bool, bytes: &[u8]) -> Result<(), String> {
        let (header, size) = image_header(gif, bytes)?;
        if self.bulk.is_none() {
            return Err("The last upload was interrupted. Reconnect Kraken Z.".into());
        }
        self.ack(&[0x36, 3])?;
        let mut table = [None; SLOTS];
        for (i, entry) in table.iter_mut().enumerate() {
            *entry = self.bucket(i)?;
        }
        let (index, start) = self.slots.plan(&table, size)?;
        let old = table[index];
        if self.bucket(index)? != old {
            return Err(CHANGED.into());
        }

        // From here on, a failed operation leaves the device state uncertain.
        // Drop the endpoint on error (cancels queued transfers); never guess
        // ownership or consume another slot to recover from a failed write.
        let mut bulk = self.bulk.take().unwrap();
        let id = index as u8;
        self.ack(&[0x32, 2, id])?;
        if let Some(previous) = old {
            // A populated bucket requires two deletes. After the first, the
            // firmware may clear it or invalidate its final flag in place.
            if let Some(mid) = self.bucket(index)?
                && (mid.start != previous.start || mid.size != previous.size)
            {
                return Err(CHANGED.into());
            }
            self.ack(&[0x32, 2, id])?;
        }
        if self.bucket(index)?.is_some() {
            return Err(CHANGED.into());
        }
        let [a, b] = start.to_le_bytes();
        let [c, d] = size.to_le_bytes();
        self.ack(&[0x32, 1, id, id + 1, a, b, c, d, 1])?;
        self.ack(&[0x36, 1, id])?;

        // The 20-byte short packet MUST finish before the unpadded payload.
        if let Err(error) = bulk.write(&header).and_then(|_| bulk.write(bytes)) {
            drop(bulk);
            let _ = self.ack(&[0x36, 2]);
            return Err(error);
        }
        self.ack(&[0x36, 2])?;
        let written = self.bucket(index)?.ok_or(CHANGED)?;
        if written.start != start || written.size != size {
            return Err(CHANGED.into());
        }
        self.ack(&[0x38, 1, 4, id])?;
        table[index] = Some(written);
        self.slots.record(table, index);
        self.bulk = Some(bulk);
        Ok(())
    }

    fn bucket(&self, index: usize) -> Result<Option<Bucket>, String> {
        parse_bucket(index, &self.request(&[0x30, 4, index as u8])?)
    }

    fn ack(&self, cmd: &[u8]) -> Result<(), String> {
        let reply = self.request(cmd)?;
        if reply[14] != 1 {
            return Err(format!(
                "Kraken Z rejected command {:02X} {:02X} (code {:02X}).",
                cmd[0], cmd[1], reply[14]
            ));
        }
        Ok(())
    }

    fn send(&self, cmd: &[u8]) -> Result<(), String> {
        // Do not mistake a stale reply or unsolicited status for this request.
        let mut report = [0; 64];
        for _ in 0..64 {
            if self.hid.read_timeout(&mut report, 0).map_err(hid_error)? == 0 {
                report.fill(0);
                report[..cmd.len()].copy_from_slice(cmd);
                if self.hid.write(&report).map_err(hid_error)? != report.len() {
                    return Err("Could not send the entire HID report to Kraken Z.".into());
                }
                return Ok(());
            }
        }
        Err("Kraken Z HID is busy. If another app is using the cooler, close it and retry.".into())
    }

    fn request(&self, cmd: &[u8]) -> Result<Report, String> {
        self.send(cmd)?;
        let deadline = Instant::now() + TIMEOUT;
        let mut report = [0; 64];
        while let Some(remaining) = deadline.checked_duration_since(Instant::now()) {
            let millis = remaining.as_millis().max(1) as i32;
            let n = self
                .hid
                .read_timeout(&mut report, millis)
                .map_err(hid_error)?;
            if n == 0 {
                break;
            }
            if matches_reply(cmd, &report[..n])? {
                return Ok(report);
            }
        }
        Err(format!(
            "Kraken Z did not respond to command {:02X} {:02X}.",
            cmd[0], cmd[1]
        ))
    }
}

fn hid_error(error: hidapi::HidError) -> String {
    format!("Kraken Z HID error: {error}")
}

fn matches_reply(cmd: &[u8], report: &[u8]) -> Result<bool, String> {
    if !report.starts_with(&[cmd[0] + 1, cmd[1]]) {
        return Ok(false);
    }
    if report.len() != 64 {
        return Err("Incomplete HID response from Kraken Z.".into());
    }
    Ok(true)
}

fn word(report: &Report, offset: usize) -> u16 {
    u16::from_le_bytes([report[offset], report[offset + 1]])
}

fn parse_info(r: &Report) -> Result<Info, String> {
    // Unlike write ACKs, 31 01 carries LCD data (not a result code) at 14.
    if word(r, 20) != 320 || word(r, 22) != 320 || r[24] > 100 || r[26] > 3 {
        return Err("Invalid Kraken Z display information.".into());
    }
    Ok(Info {
        brightness: r[24],
        turns: r[26],
    })
}

fn parse_status(r: &Report) -> Result<Status, String> {
    if r[14] != 1 || r[15] == 0xff || r[16] > 9 {
        return Err("Could not read the Kraken Z liquid temperature.".into());
    }
    Ok(Status {
        liquid: r[15] as f32 + r[16] as f32 / 10.0,
        pump: word(r, 17),
        fan: word(r, 23),
    })
}

#[derive(Debug, Copy, Clone, PartialEq)]
struct Bucket {
    start: u16,
    size: u16,
    flag: u8,
}

fn parse_bucket(index: usize, r: &Report) -> Result<Option<Bucket>, String> {
    if r[14] as usize != index {
        return Err(CHANGED.into());
    }
    if r[15..].iter().all(|&v| v == 0) {
        return Ok(None);
    }
    let start = word(r, 17);
    let size = word(r, 19);
    if r[15] != index as u8 + 1
        || r[16] != 2
        || r[21] != 1
        || r[22] > 1
        || r[23..].iter().any(|&v| v != 0)
        || size == 0
        || start.checked_add(size).is_none_or(|end| end > MEMORY_KIB)
    {
        return Err(format!("Unrecognized LCD memory slot {index}."));
    }
    Ok(Some(Bucket {
        start,
        size,
        flag: r[22],
    }))
}

#[derive(Default)]
struct Slots {
    expected: Option<Table>,
    owned: [Option<usize>; 2],
    active: Option<usize>,
}

impl Slots {
    fn plan(&self, table: &Table, size: u16) -> Result<(usize, u16), String> {
        if self
            .expected
            .as_ref()
            .is_some_and(|expected| expected != table)
        {
            return Err(CHANGED.into());
        }
        let mut order = std::array::from_fn::<_, SLOTS, _>(|i| i);
        order.sort_unstable_by_key(|&i| table[i].map(|b| b.start));
        let mut end = 0;
        for block in order.iter().filter_map(|&i| table[i]) {
            if block.start < end {
                return Err("LCD memory regions overlap. Upload canceled.".into());
            }
            end = block.start + block.size;
        }

        let mut candidates = self
            .owned
            .iter()
            .flatten()
            .copied()
            .filter(|&i| Some(i) != self.active)
            .peekable();
        let free = table.iter().position(Option::is_none);
        if candidates.peek().is_none() && free.is_none() {
            return Err("No free LCD slots. Existing images were left intact.".into());
        }
        // Reclaim only our own inactive allocation, never a pre-existing one.
        // A new slot is only necessary if there is no idle slot of our own.
        for target in candidates.chain(free.filter(|_| self.owned.contains(&None))) {
            let mut start = 0;
            for i in order {
                if i != target
                    && let Some(block) = table[i]
                {
                    if block.start - start >= size {
                        return Ok((target, start));
                    }
                    start = block.start + block.size;
                }
            }
            if MEMORY_KIB - start >= size {
                return Ok((target, start));
            }
        }
        Err(format!(
            "This image needs {size} KiB of contiguous LCD memory."
        ))
    }

    fn record(&mut self, table: Table, index: usize) {
        if !self.owned.contains(&Some(index)) {
            let slot = if self.owned[0].is_none() { 0 } else { 1 };
            self.owned[slot] = Some(index);
        }
        self.expected = Some(table);
        self.active = Some(index);
    }
}

pub(crate) fn image_header(gif: bool, bytes: &[u8]) -> Result<([u8; HEADER], u16), String> {
    if bytes.len() > MAX_IMAGE_BYTES {
        return Err("The image exceeds the Kraken Z display capacity.".into());
    }
    if gif {
        if bytes.len() < 14
            || !(bytes.starts_with(b"GIF89a") || bytes.starts_with(b"GIF87a"))
            || bytes[6..10] != [0x40, 1, 0x40, 1]
            || bytes.last() != Some(&0x3b)
        {
            return Err("Expected a complete 320×320 GIF.".into());
        }
    } else if bytes.len() != 320 * 320 * 4 {
        return Err("Expected a 320×320 RGB0 frame.".into());
    }
    let mut header = [0; HEADER];
    header[..12].copy_from_slice(&[
        0x12, 0xfa, 1, 0xe8, 0xab, 0xcd, 0xef, 0x98, 0x76, 0x54, 0x32, 0x10,
    ]);
    header[12] = if gif { 1 } else { 2 };
    header[16..].copy_from_slice(&(bytes.len() as u32).to_le_bytes());
    Ok((header, (bytes.len() + HEADER).div_ceil(1024) as u16))
}

// Reuse a small queue of 512-byte transfers so the Windows scheduler need not
// wake the backend thread once for every packet of a live 400 KiB frame.
struct BulkOut {
    endpoint: Endpoint<Bulk, Out>,
    free: Vec<Buffer>,
}

impl BulkOut {
    fn write(&mut self, bytes: &[u8]) -> Result<(), String> {
        let deadline = Instant::now() + Duration::from_secs(15);
        for chunk in bytes.chunks(PACKET) {
            let mut buffer = match self.free.pop() {
                Some(buffer) => buffer,
                None => self.complete(deadline)?,
            };
            buffer.clear();
            buffer.extend_from_slice(chunk);
            self.endpoint.submit(buffer);
        }
        while self.endpoint.pending() != 0 {
            let buffer = self.complete(deadline)?;
            self.free.push(buffer);
        }
        Ok(())
    }

    fn complete(&mut self, deadline: Instant) -> Result<Buffer, String> {
        let transfer = deadline
            .checked_duration_since(Instant::now())
            .and_then(|left| self.endpoint.wait_next_complete(left.min(TIMEOUT)))
            .ok_or("LCD upload timed out.")?;
        transfer
            .status
            .map_err(|e| format!("USB upload failed: {e}"))?;
        if transfer.actual_len != transfer.buffer.len() {
            return Err("Incomplete LCD image transfer.".into());
        }
        Ok(transfer.buffer)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn occupied(start: u16, size: u16) -> Option<Bucket> {
        Some(Bucket {
            start,
            size,
            flag: 1,
        })
    }

    #[test]
    fn alternating_frames_preserve_existing_slots_and_fit_exact_hole() {
        let mut table = [None; SLOTS];
        table[0] = occupied(902, MEMORY_KIB - 902);
        table[2] = occupied(0, 100);
        let mut slots = Slots::default();
        for frame in 0..40 {
            let (target, start) = slots.plan(&table, 401).unwrap();
            assert_eq!(
                (target, start),
                if frame % 2 == 0 { (1, 100) } else { (3, 501) }
            );
            table[target] = occupied(start, 401);
            slots.record(table, target);
        }
        assert!(slots.plan(&table, 402).is_err());
        table[1] = occupied(101, 400);
        assert!(slots.plan(&table, 401).is_err());
    }

    #[test]
    fn refuses_overlaps_and_exhaustion_even_when_bytes_are_free() {
        let slots = Slots::default();
        let mut table = std::array::from_fn(|i| occupied(i as u16, 1));
        assert!(slots.plan(&table, 1).is_err());
        table[0] = None;
        table[4] = occupied(5, 1);
        assert!(slots.plan(&table, 1).is_err());
        table[4] = occupied(4, 1);
        assert_eq!(slots.plan(&table, MEMORY_KIB - 16).unwrap(), (0, 16));
    }

    #[test]
    fn bucket_index_is_not_an_ack_and_unknown_data_is_not_empty() {
        let mut report = [0; 64];
        report[14] = 7;
        assert_eq!(parse_bucket(7, &report).unwrap(), None);
        assert!(parse_bucket(6, &report).is_err());
        report[63] = 1;
        assert!(parse_bucket(7, &report).is_err());
        report[63] = 0;
        report[15..23].copy_from_slice(&[8, 2, 0x34, 0x12, 0x91, 1, 1, 1]);
        assert_eq!(parse_bucket(7, &report).unwrap(), occupied(0x1234, 401));
        report[18] = 0xff;
        assert!(parse_bucket(7, &report).is_err());
    }

    #[test]
    fn skips_unsolicited_and_unrelated_replies_and_rejects_short_reads() {
        let cmd = [0x30, 1];
        assert!(!matches_reply(&cmd, &[0x75, 1]).unwrap());
        assert!(!matches_reply(&cmd, &[0x31, 4]).unwrap());
        assert!(matches_reply(&cmd, &[0x31, 1, 0]).is_err());
        let mut report = [0; 64];
        report[..2].copy_from_slice(&[0x31, 1]);
        report[14] = 4;
        report[20..27].copy_from_slice(&[0x40, 1, 0x40, 1, 50, 1, 3]);
        assert!(matches_reply(&cmd, &report).unwrap());
        assert_eq!(
            parse_info(&report).unwrap(),
            Info {
                brightness: 50,
                turns: 3
            }
        );
        report[26] = 4;
        assert!(parse_info(&report).is_err());
    }

    #[test]
    fn status_rejects_fault_instead_of_reporting_a_temperature() {
        let mut report = [0; 64];
        report[14..19].copy_from_slice(&[1, 24, 3, 0x69, 3]);
        report[23..25].copy_from_slice(&[0x23, 4]);
        let s = parse_status(&report).unwrap();
        assert_eq!((s.liquid, s.pump, s.fan), (24.3, 873, 1059));
        report[15..17].fill(0xff);
        assert!(parse_status(&report).is_err());
    }

    #[test]
    fn descriptor_excludes_header_but_reservation_includes_it() {
        let (header, size) = image_header(false, &vec![0; 409_600]).unwrap();
        assert_eq!(size, 401);
        assert_eq!(header[12..], [2, 0, 0, 0, 0, 64, 6, 0]);
        assert!(image_header(true, b"GIF89a").is_err());
    }
}
