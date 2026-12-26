//! Short interactive window for Windows Intel integrated adapters.
//!
//! On the UHD/101.7088 test machine sparse requests can block for hundreds
//! of ms inside Queue::submit, with both Vulkan and DX12. Polling or empty
//! submissions did not help. Clear one dedicated word while editing, never
//! the image, scene buffers or textures. Stop completely after inactivity.
use anyhow::{Context, Result};
use std::{
    sync::{Arc, Condvar, Mutex},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use wgpu::{AdapterInfo, BufferDescriptor, BufferUsages, Device, DeviceType, Queue};

const INTERVAL: Duration = Duration::from_millis(12);
const DEFAULT_MS: u32 = 2500;

fn window(vendor: u32, kind: DeviceType, value: Option<&str>) -> Result<Option<Duration>> {
    if vendor != 0x8086 || kind != DeviceType::IntegratedGpu {
        return Ok(None);
    }
    let ms = value
        .map(str::parse::<u32>)
        .transpose()
        .context("VIOLET_GPU_WARM_MS must be a nonnegative millisecond count")?
        .unwrap_or(DEFAULT_MS);
    let limit = Duration::from_millis(ms.into());
    Ok((limit > INTERVAL).then_some(limit))
}

enum Timer {
    Asleep,
    Armed { next: Instant, until: Instant },
    Closed,
}
impl Timer {
    fn arm(now: Instant, duration: Duration) -> Self {
        Self::Armed {
            next: now + INTERVAL,
            until: now + duration,
        }
    }

    fn delay(&mut self, now: Instant) -> Option<Duration> {
        if let Self::Armed { next, until } = self {
            if now < *until && *next < *until {
                return Some(next.saturating_duration_since(now));
            }
            *self = Self::Asleep;
        }
        None
    }
}

#[derive(Clone)]
struct Wake(Arc<(Mutex<Timer>, Condvar)>);
impl Wake {
    fn set(&self, next: Timer) {
        let (timer, ready) = &*self.0;
        *timer.lock().unwrap() = next;
        ready.notify_one();
    }
    fn run(self, device: Device, queue: Queue) {
        let (timer, ready) = &*self.0;
        let mut active = timer.lock().unwrap();
        let mut word = None;
        loop {
            match active.delay(Instant::now()) {
                Some(Duration::ZERO) => {
                    // Serialize with pause() so no pulse flushes a partially
                    // uploaded frame. No catch-up submissions after a pause.
                    let buffer = word.get_or_insert_with(|| {
                        device.create_buffer(&BufferDescriptor {
                            label: Some("Intel interactive window"),
                            size: 4,
                            usage: BufferUsages::COPY_DST,
                            mapped_at_creation: false,
                        })
                    });
                    let mut encoder = device.create_command_encoder(&Default::default());
                    encoder.clear_buffer(buffer, 0, None);
                    if queue.submit([encoder.finish()]).is_none() {
                        return;
                    }
                    if let Timer::Armed { next, .. } = &mut *active {
                        *next = Instant::now() + INTERVAL;
                    }
                }
                Some(delay) => active = ready.wait_timeout(active, delay).unwrap().0,
                None if matches!(*active, Timer::Closed) => return,
                None => active = ready.wait(active).unwrap(),
            }
        }
    }
}

/// One sleeper per device, shared by every resident scene.
pub(crate) struct Interactive {
    duration: Duration,
    wake: Wake,
    thread: Option<JoinHandle<()>>,
}
impl Interactive {
    pub(crate) fn new(info: &AdapterInfo, device: &Device, queue: &Queue) -> Result<Option<Self>> {
        let setting = std::env::var("VIOLET_GPU_WARM_MS").ok();
        let Some(duration) = window(info.vendor, info.device_type, setting.as_deref())? else {
            return Ok(None);
        };
        let wake = Wake(Arc::new((Mutex::new(Timer::Asleep), Condvar::new())));
        let (worker, device, queue) = (wake.clone(), device.clone(), queue.clone());
        let thread = thread::Builder::new()
            .name("violet-gpu-window".into())
            .spawn(move || worker.run(device, queue))?;
        Ok(Some(Self {
            duration,
            wake,
            thread: Some(thread),
        }))
    }
    pub(crate) fn pause(&self) {
        *self.wake.0.0.lock().unwrap() = Timer::Asleep;
    }
    pub(crate) fn complete(&self) {
        self.wake.set(Timer::arm(Instant::now(), self.duration));
    }
}
impl Drop for Interactive {
    fn drop(&mut self) {
        self.wake.set(Timer::Closed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn intel_only_and_zero_disables() -> Result<()> {
        use DeviceType::{DiscreteGpu, IntegratedGpu};
        assert_eq!(
            window(0x8086, IntegratedGpu, None)?,
            Some(Duration::from_millis(DEFAULT_MS.into()))
        );
        assert_eq!(window(0x8086, IntegratedGpu, Some("0"))?, None);
        assert_eq!(window(0x8086, DiscreteGpu, None)?, None);
        assert_eq!(window(0x10de, IntegratedGpu, Some("100"))?, None);
        assert_eq!(
            window(0x8086, IntegratedGpu, Some("850"))?,
            Some(Duration::from_millis(850))
        );
        assert!(window(0x8086, IntegratedGpu, Some("bad")).is_err());
        Ok(())
    }

    #[test]
    fn timer_expires_and_real_frames_extend_it() {
        let t = Instant::now();
        let mut timer = Timer::arm(t, INTERVAL * 3);
        assert_eq!(timer.delay(t), Some(INTERVAL));
        assert_eq!(timer.delay(t + INTERVAL), Some(Duration::ZERO));
        timer = Timer::arm(t + INTERVAL, INTERVAL * 3);
        assert_eq!(timer.delay(t + INTERVAL * 3), Some(Duration::ZERO));
        assert_eq!(timer.delay(t + INTERVAL * 4), None);
        assert!(matches!(timer, Timer::Asleep));
    }
}
