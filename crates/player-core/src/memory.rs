use crate::{Command, CommandError, DecoderMode, Event, Session, Signal, Source, State};
use std::{cell::Cell, time::Duration};

/// 内存源中每个字节代表一帧灰度样本。只校验流向，不涉及媒体解码。
struct MemoryInput<'a> {
    generation: u64,
    samples: std::slice::Iter<'a, u8>,
}

impl<'a> MemoryInput<'a> {
    fn new(generation: u64, samples: &'a [u8]) -> Self {
        Self {
            generation,
            samples: samples.iter(),
        }
    }

    fn read(&mut self) -> Result<(u64, u8), CommandError> {
        let sample = self.samples.next().ok_or(CommandError::SelfTestFailed)?;
        Ok((self.generation, *sample))
    }
}

#[derive(Default)]
struct HeadlessOutput {
    frames: usize,
    sum: u64,
}

impl HeadlessOutput {
    fn write(
        &mut self,
        session: &mut Session<impl crate::Clock>,
        (generation, sample): (u64, u8),
    ) -> Result<(), CommandError> {
        if session.report(generation, Signal::Presented)? {
            self.frames += 1;
            self.sum += u64::from(sample);
        }
        Ok(())
    }
}

/// 以虚拟时钟运行两个内存源，校验旧帧隔离、暂停、排空与释放，返回实际事件。
pub fn self_test() -> Result<Vec<Event>, CommandError> {
    let time = Cell::new(Duration::ZERO);
    let mut session = Session::new(|| time.get());
    let mut output = HeadlessOutput::default();
    session.send(Command::Open(Source::Memory, DecoderMode::Auto))?;
    let mut first = MemoryInput::new(session.generation(), &[1, 2, 255]);
    session.report(first.generation, Signal::Tracks)?;
    output.write(&mut session, first.read()?)?;
    time.set(Duration::from_millis(20));
    session.send(Command::Pause)?;
    time.set(Duration::from_millis(100));
    session.send(Command::Resume)?;
    if session.position() != Duration::from_millis(20) {
        return Err(CommandError::SelfTestFailed);
    }
    output.write(&mut session, first.read()?)?;
    session.send(Command::Switch(Source::Memory))?;
    let mut second = MemoryInput::new(session.generation(), &[4, 8]);
    session.report(second.generation, Signal::Tracks)?;
    output.write(&mut session, first.read()?)?;
    output.write(&mut session, second.read()?)?;
    time.set(Duration::from_millis(120));
    output.write(&mut session, second.read()?)?;
    session.report(second.generation, Signal::Drained)?;
    if output.frames != 4 || output.sum != 15 || session.state() != State::Ended {
        return Err(CommandError::SelfTestFailed);
    }
    session.send(Command::Stop)?;
    session.send(Command::Shutdown)?;
    Ok(session.drain_events().collect())
}
