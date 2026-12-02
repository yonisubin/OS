//! virtio-input driver: keyboards, tablets and mice reporting Linux evdev
//! events. Each device becomes `/dev/input/eventN`.

use super::{Queue, Transport, DESC_F_WRITE, QUEUE_SIZE};
use crate::mm::{frame, phys_to_virt};
use crate::sync::{SpinLock, WaitQueue};
use abi::input::{AbsInfo, InputEvent};
use alloc::collections::VecDeque;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;

const CFG_ID_NAME: u8 = 0x01;
const CFG_EV_BITS: u8 = 0x11;
const CFG_ABS_INFO: u8 = 0x12;
/// Events kept for readers before the oldest are dropped.
const MAX_QUEUED: usize = 1024;

struct Inner {
    queue: Queue,
    /// Page holding QUEUE_SIZE 8-byte event buffers.
    bufs: usize,
    events: VecDeque<InputEvent>,
}

pub struct InputDevice {
    transport: Transport,
    inner: SpinLock<Inner>,
    pub readers: WaitQueue,
    pub name: String,
    /// Range of ABS_X and ABS_Y (absolute pointers only).
    pub abs: [Option<AbsInfo>; 2],
}

static DEVICES: SpinLock<Vec<Arc<InputDevice>>> = SpinLock::new(Vec::new());

/// All input devices, in probe order (index = N of eventN).
pub fn devices() -> Vec<Arc<InputDevice>> {
    DEVICES.lock().clone()
}

/// Selects a config item; returns its payload.
fn config(t: &Transport, select: u8, subsel: u8) -> Vec<u8> {
    t.config_write8(0, select);
    t.config_write8(1, subsel);
    let size = t.config_read8(2) as usize;
    (0..size.min(128)).map(|i| t.config_read8(8 + i)).collect()
}

impl InputDevice {
    /// # Safety
    /// `base` must map a virtio-mmio register block.
    pub unsafe fn probe(base: usize) -> Option<Arc<InputDevice>> {
        // SAFETY: forwarded from the caller.
        let t = unsafe { Transport::new(base) };
        if t.device_id() != super::DEVICE_INPUT || t.version() != 2 || !t.begin_init() {
            return None;
        }
        let mut queue = Queue::new(&t, 0)?;
        let _status = Queue::new(&t, 1)?;
        let bufs = phys_to_virt(frame::alloc_page()?);
        for i in 0..QUEUE_SIZE {
            queue.set_desc(i, bufs + 8 * i, 8, DESC_F_WRITE, 0);
            queue.submit(i as u16);
        }
        t.finish_init();
        t.notify(0);
        let name = String::from_utf8_lossy(&config(&t, CFG_ID_NAME, 0)).into_owned();
        let has = |ev: u16| !config(&t, CFG_EV_BITS, ev as u8).is_empty();
        let mut abs = [None, None];
        if has(abi::input::EV_ABS) {
            for (axis, slot) in abs.iter_mut().enumerate() {
                let c = config(&t, CFG_ABS_INFO, axis as u8);
                if c.len() >= 8 {
                    let v = |i: usize| i32::from_le_bytes([c[i], c[i + 1], c[i + 2], c[i + 3]]);
                    *slot = Some(AbsInfo {
                        minimum: v(0),
                        maximum: v(4),
                        ..Default::default()
                    });
                }
            }
        }
        let dev = Arc::new(InputDevice {
            transport: t,
            inner: SpinLock::new(Inner {
                queue,
                bufs,
                events: VecDeque::new(),
            }),
            readers: WaitQueue::new(),
            name,
            abs,
        });
        DEVICES.lock().push(dev.clone());
        Some(dev)
    }

    /// Moves completed events into the read queue and recycles buffers.
    fn collect(&self) -> bool {
        let mut g = self.inner.lock();
        let inner = &mut *g;
        let mut got = false;
        let (sec, usec) = {
            let ns = crate::time::realtime_ns();
            ((ns / 1_000_000_000) as u32, (ns / 1000 % 1_000_000) as u32)
        };
        while let Some((id, _len)) = inner.queue.pop_used_elem() {
            let i = id as usize % QUEUE_SIZE;
            // SAFETY: buffer `i` of our event page, written by the device.
            let raw = unsafe { core::ptr::read_volatile((inner.bufs + 8 * i) as *const [u8; 8]) };
            if inner.events.len() >= MAX_QUEUED {
                inner.events.pop_front();
            }
            inner.events.push_back(InputEvent {
                sec,
                usec,
                kind: u16::from_le_bytes([raw[0], raw[1]]),
                code: u16::from_le_bytes([raw[2], raw[3]]),
                value: i32::from_le_bytes([raw[4], raw[5], raw[6], raw[7]]),
            });
            inner.queue.submit(i as u16);
            got = true;
        }
        if got {
            self.transport.notify(0);
        }
        got
    }

    pub fn has_events(&self) -> bool {
        !self.inner.lock().events.is_empty()
    }

    /// Takes up to `max` queued events.
    pub fn take(&self, max: usize) -> Vec<InputEvent> {
        let mut g = self.inner.lock();
        let n = max.min(g.events.len());
        g.events.drain(..n).collect()
    }
}

/// PLIC handler for all input devices.
pub fn interrupt() {
    for d in devices() {
        if d.transport.ack_interrupt() != 0 && d.collect() {
            d.readers.wake_all();
            crate::fs::poll::notify();
        }
    }
}
