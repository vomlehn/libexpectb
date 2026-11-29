//! An interactive session: once a script has finished, copy what the user
//! types to the I/O object, and what the I/O object sends to the user,
//! until one of them ends, as expect(1)'s interact does.

use crate::io::Io;
use crate::ExpectbExecutorError;
use nix::errno::Errno;
use nix::poll::{poll, PollFd, PollFlags};
use std::io::Write;
use std::os::unix::io::RawFd;
use std::time::Duration;
use termios::{cfmakeraw, tcsetattr, Termios, TCSANOW};

/// The size of each copy, in either direction
const COPY_SIZE: usize = 4096;

/// The file descriptor of standard input
const STDIN: RawFd = 0;

/// Puts a terminal into raw mode, and puts it back as it was when dropped,
/// however the session ends.
struct RawMode {
    /// The terminal's file descriptor
    fd: RawFd,
    /// The terminal's settings before raw mode
    saved: Termios,
}

impl RawMode {
    /// Put a terminal into raw mode, so that each key the user types is
    /// passed on at once, with no echo, and special keys such as Ctrl-C
    /// go to the other end rather than to expectb.
    ///
    /// # Arguments
    ///
    /// * `fd` - The terminal's file descriptor
    ///
    /// # Returns
    ///
    /// The guard, or None if `fd` isn't a terminal.
    ///
    /// # Errors
    ///
    /// Returns an error if the terminal's settings can't be changed.
    fn enter(fd: RawFd) -> Result<Option<RawMode>, ExpectbExecutorError> {
        if !nix::unistd::isatty(fd).unwrap_or(false) {
            return Ok(None);
        }
        let saved = Termios::from_fd(fd)?;
        let mut raw = saved;
        cfmakeraw(&mut raw);
        tcsetattr(fd, TCSANOW, &raw)?;
        Ok(Some(RawMode { fd, saved }))
    }
}

impl Drop for RawMode {
    fn drop(&mut self) {
        // Nothing can be done if this fails, and the session is over
        let _ = tcsetattr(self.fd, TCSANOW, &self.saved);
    }
}

/// Copy between the user and an I/O object until the I/O object ends.
/// When standard input ends first, which only happens when it isn't a
/// terminal, since a terminal in raw mode passes Ctrl-D on as a byte, the
/// I/O object's output is still shown until it ends too.
///
/// # Arguments
///
/// * `io`       - The I/O object
/// * `leftover` - Input the script read but didn't consume, which is shown
///                to the user first
///
/// # Errors
///
/// Returns an error if the I/O object has no file descriptor to wait on,
/// or if a read or write fails.
pub fn interact(
    io: &mut dyn Io,
    leftover: &[u8],
) -> Result<(), ExpectbExecutorError> {
    let io_fd = io.raw_fd().ok_or(ExpectbExecutorError::CantInteract)?;
    let mut stdout = std::io::stdout();
    stdout.write_all(leftover)?;
    stdout.flush()?;

    let raw = RawMode::enter(STDIN)?;
    let mut buf = vec![0u8; COPY_SIZE];
    let mut stdin_open = true;

    loop {
        // A negative descriptor is ignored by poll, once stdin has ended
        let stdin_fd = if stdin_open { STDIN } else { -1 };
        let mut fds = [
            PollFd::new(stdin_fd, PollFlags::POLLIN),
            PollFd::new(io_fd, PollFlags::POLLIN),
        ];
        match poll(&mut fds, -1) {
            Err(Errno::EINTR) => continue,
            Err(e) => return Err(std::io::Error::from(e).into()),
            Ok(_) => {}
        }
        let ready = |fd: &PollFd| {
            fd.revents().map_or(false, |r| {
                r.intersects(
                    PollFlags::POLLIN | PollFlags::POLLHUP | PollFlags::POLLERR,
                )
            })
        };

        if ready(&fds[1]) {
            match io.read(&mut buf, Some(Duration::from_millis(1)))? {
                None => {}
                Some(0) => return Ok(()),
                Some(n) => {
                    stdout.write_all(&buf[..n])?;
                    stdout.flush()?;
                }
            }
        }
        if stdin_open && ready(&fds[0]) {
            // Read the descriptor itself: std::io::stdin() keeps a buffer
            // of its own, which poll can't see
            let n = match nix::unistd::read(STDIN, &mut buf) {
                Err(Errno::EINTR) => continue,
                Err(e) => return Err(std::io::Error::from(e).into()),
                Ok(n) => n,
            };
            if n == 0 {
                stdin_open = false;
                continue;
            }
            // In raw mode Enter is a return; a program on a pipe wants the
            // newline a pseudo-terminal would have made of it
            if raw.is_some() && io.enter_is_newline() {
                for byte in &mut buf[..n] {
                    if *byte == b'\r' {
                        *byte = b'\n';
                    }
                }
            }
            let mut sent = 0;
            while sent < n {
                sent += io.write(&buf[sent..n])?;
            }
        }
    }
}

/// What an interact inside a script needs while it runs, made by
/// Expectb::new so that the session allocates nothing.
pub struct InteractRoom {
    /// The matcher of what the person types
    input: crate::matcher::Matcher,
    /// The matcher of what the I/O object sends
    output: crate::matcher::Matcher,
    /// What the person has typed that may still match, held back
    held: Vec<u8>,
    /// The last bytes the I/O object sent, as a ring, for an output
    /// clause's name
    window: Vec<u8>,
    /// How many bytes have gone into the window
    window_count: usize,
    /// Room for what a clause matched: what is held, for an input
    /// clause, or what is taken from the window, for an output one
    matched: Vec<u8>,
    /// A read of what the person types
    typed: Vec<u8>,
}

impl InteractRoom {
    /// Make the room an interact needs.
    ///
    /// # Arguments
    ///
    /// * `input`  - What the matcher of what is typed needs
    /// * `output` - What the matcher of what the I/O object sends needs
    /// * `held`   - The most it holds back of what is typed
    /// * `window` - The most it keeps of what the I/O object sends
    /// * `read`   - The size of a read
    ///
    /// # Returns
    ///
    /// The room.
    pub fn new(
        input: &crate::matcher::MatchSizing,
        output: &crate::matcher::MatchSizing,
        held: usize,
        window: usize,
        read: usize,
    ) -> InteractRoom {
        InteractRoom {
            input: crate::matcher::Matcher::new(input),
            output: crate::matcher::Matcher::new(output),
            held: Vec::with_capacity(held.max(1)),
            window: vec![0; window.max(1)],
            window_count: 0,
            matched: Vec::with_capacity(held.max(window).max(1)),
            typed: vec![0; read.max(1)],
        }
    }

    /// Add a byte the I/O object sent to the window, dropping the oldest
    /// once it is full.
    ///
    /// # Arguments
    ///
    /// * `byte` - The byte
    fn keep(&mut self, byte: u8) {
        let len = self.window.len();
        self.window[self.window_count % len] = byte;
        self.window_count += 1;
    }

    /// Copy the last bytes the I/O object sent out of the window, into
    /// matched, keeping at most the window's size of them.
    ///
    /// # Arguments
    ///
    /// * `want` - How many
    fn take_matched(&mut self, want: usize) {
        let len = self.window.len();
        let want = want.min(len).min(self.window_count);
        self.matched.clear();
        for n in self.window_count - want..self.window_count {
            self.matched.push(self.window[n % len]);
        }
    }
}

/// Where the person at the terminal is: standard input and output, or
/// /dev/tty when the I/O object is standard input and output itself.
struct Person {
    /// Where what they type is read
    input: RawFd,
    /// Where what they are shown is written
    output: RawFd,
    /// /dev/tty, if it was opened, kept open while the session runs
    _tty: Option<std::fs::File>,
}

impl Person {
    /// Find the person.
    ///
    /// # Arguments
    ///
    /// * `stdio` - True if the I/O object is standard input and output
    ///
    /// # Returns
    ///
    /// Where they are.
    ///
    /// # Errors
    ///
    /// Returns an error if /dev/tty is wanted and can't be opened.
    fn find(stdio: bool) -> Result<Person, ExpectbExecutorError> {
        use std::os::unix::io::AsRawFd;
        if !stdio {
            return Ok(Person {
                input: STDIN,
                output: 1,
                _tty: None,
            });
        }
        // A short path is made a C string on the stack, so opening it
        // allocates nothing
        let tty = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open("/dev/tty")
            .map_err(|_| ExpectbExecutorError::CantInteract)?;
        let fd = tty.as_raw_fd();
        Ok(Person {
            input: fd,
            output: fd,
            _tty: Some(tty),
        })
    }

    /// Show the person bytes.
    ///
    /// # Arguments
    ///
    /// * `bytes` - The bytes
    ///
    /// # Errors
    ///
    /// Returns an error if the write fails.
    fn show(&self, mut bytes: &[u8]) -> Result<(), ExpectbExecutorError> {
        while !bytes.is_empty() {
            match nix::unistd::write(self.output, bytes) {
                Err(Errno::EINTR) => continue,
                Err(e) => return Err(std::io::Error::from(e).into()),
                Ok(n) => bytes = &bytes[n..],
            }
        }
        Ok(())
    }
}

/// A clause of an interact that watches one side: what the person types,
/// or what the I/O object sends.
#[derive(Clone)]
pub struct Watch {
    /// The name what it matched is bound to
    name: crate::value::NameRef,
    /// The pattern
    pattern: crate::pattern::Pattern,
    /// The commands to execute when it matches
    cmds: crate::cmd::Cmds,
}

impl Watch {
    /// Make a clause.
    ///
    /// # Arguments
    ///
    /// * `name`    - The name what it matched is bound to
    /// * `pattern` - The pattern
    /// * `cmds`    - The commands to execute when it matches
    ///
    /// # Returns
    ///
    /// The clause.
    pub fn new(
        name: crate::value::NameRef,
        pattern: crate::pattern::Pattern,
        cmds: crate::cmd::Cmds,
    ) -> Watch {
        Watch {
            name,
            pattern,
            cmds,
        }
    }
}

/// An end clause of an interact, eof or timeout: its name, if any, and
/// commands.
#[derive(Clone)]
pub struct End {
    /// The name, if any
    name: Option<crate::value::NameRef>,
    /// The commands
    cmds: crate::cmd::Cmds,
}

impl End {
    /// Make a clause.
    ///
    /// # Arguments
    ///
    /// * `name` - The name, if any
    /// * `cmds` - The commands
    ///
    /// # Returns
    ///
    /// The clause.
    pub fn new(
        name: Option<crate::value::NameRef>,
        cmds: crate::cmd::Cmds,
    ) -> End {
        End { name, cmds }
    }
}

/// interact, inside a script: copy between the person and the I/O
/// object, running a clause's commands when what one of them sends
/// matches its pattern, until a break, the end of the I/O object's input
/// or the person's.
#[derive(Clone)]
pub struct Interact {
    /// The clauses on what the person types, in order
    inputs: Vec<Watch>,
    /// The clauses on what the I/O object sends, in order
    outputs: Vec<Watch>,
    /// What to do when nothing comes for the within time, if anything
    timeout: Option<End>,
    /// What to do when the I/O object's input ends, if anything
    eof: Option<End>,
    /// Its options: within and anycase
    options: crate::cmd::MatchOptions,
    /// The input clauses' patterns, compiled
    input_prog: crate::nfa::Program,
    /// The output clauses' patterns, compiled
    output_prog: crate::nfa::Program,
    /// The slot its value goes in, if it is assigned, once resolved
    value_slot: Option<usize>,
}

impl Interact {
    /// Make an interact, compiling its clauses' patterns.
    ///
    /// # Arguments
    ///
    /// * `options` - Its options
    /// * `inputs`  - The clauses on what the person types
    /// * `outputs` - The clauses on what the I/O object sends
    /// * `timeout` - What to do when nothing comes in time, if anything
    /// * `eof`     - What to do when the I/O object's input ends
    ///
    /// # Returns
    ///
    /// The command.
    pub fn new(
        options: crate::cmd::MatchOptions,
        inputs: Vec<Watch>,
        outputs: Vec<Watch>,
        timeout: Option<End>,
        eof: Option<End>,
    ) -> Interact {
        let compile = |watches: &[Watch]| {
            let patterns: Vec<&crate::pattern::Pattern> =
                watches.iter().map(|w| &w.pattern).collect();
            match patterns.iter().any(|p| p.has_names()) {
                true => crate::nfa::Program::default(),
                false => crate::nfa::Program::compile(&patterns),
            }
        };
        Interact {
            input_prog: compile(&inputs),
            output_prog: compile(&outputs),
            inputs,
            outputs,
            timeout,
            eof,
            options,
            value_slot: None,
        }
    }

    /// Resolve the clauses: their patterns, then their names and commands,
    /// each in a block of its own, where a break leaves the interact.
    ///
    /// # Arguments
    ///
    /// * `r`    - The resolver
    /// * `slot` - The slot its value goes in, if it is assigned
    pub(crate) fn resolve_interact(
        &mut self,
        r: &mut crate::resolve::Resolver,
        slot: Option<usize>,
    ) {
        use crate::resolve::{BindHow, Size};
        use crate::value::NameType;
        let line = self.options.line;
        self.value_slot = slot;
        if self.options.peek {
            r.error(line, "interact doesn't take peek");
        }
        let mut held = Size::default();
        let mut window = Size::default();
        for (side, watches) in
            [("input", &mut self.inputs), ("output", &mut self.outputs)]
        {
            for w in watches.iter_mut() {
                w.pattern.resolve(r);
                if w.pattern.has_names() {
                    r.error(
                        line,
                        "an interact's patterns can't use names yet: write \
                         the pattern out",
                    );
                }
                if w.pattern.anchored() {
                    r.error(
                        line,
                        "an interact's patterns search what comes, so they \
                         can't start with ^",
                    );
                }
                let longest = w.pattern.max_len(r);
                match (side, longest) {
                    ("input", Some(len)) => held = held.most(len),
                    ("input", None) => r.error(
                        line,
                        "an input pattern needs a longest match, as what \
                         the person types is held back while it may match",
                    ),
                    (_, Some(len)) => window = window.most(len),
                    (_, None) => {
                        window = window.most(match self.options.max {
                            crate::cmd::Limit::Bytes(n) => Size::bytes(n),
                            _ => Size::match_max(),
                        })
                    }
                }
            }
        }
        let clauses = r.enter_interact(line);
        r.enter_loop(slot);
        let (held_most, window_most) = (held, window);
        for (keep, watches) in [
            (held_most, &mut self.inputs),
            (window_most, &mut self.outputs),
        ] {
            for w in watches.iter_mut() {
                r.push();
                r.bind_new(
                    &mut w.name,
                    NameType::Value,
                    Some(keep),
                    BindHow::Untyped,
                );
                w.cmds.resolve(r);
                r.pop();
            }
        }
        for end in [&mut self.timeout, &mut self.eof].into_iter().flatten() {
            r.push();
            if let Some(name) = &mut end.name {
                r.bind_new(
                    name,
                    NameType::Value,
                    Some(Size::default()),
                    BindHow::Untyped,
                );
            }
            end.cmds.resolve(r);
            r.pop();
        }
        r.leave_loop();
        r.leave_interact(clauses);
        r.note_interact(crate::resolve::InteractNeeds {
            held,
            window,
            input: Self::prog_sizing(&self.input_prog),
            output: Self::prog_sizing(&self.output_prog),
        });
    }

    /// Give the blocks of commands inside the interact.
    ///
    /// # Returns
    ///
    /// The blocks.
    pub(crate) fn blocks(&self) -> Vec<&crate::cmd::Cmds> {
        let mut blocks: Vec<&crate::cmd::Cmds> = self
            .inputs
            .iter()
            .chain(&self.outputs)
            .map(|w| &w.cmds)
            .collect();
        blocks.extend(
            [&self.timeout, &self.eof]
                .into_iter()
                .flatten()
                .map(|e| &e.cmds),
        );
        blocks
    }

    /// Work out what a matcher needs to run one of the interact's own
    /// programs.
    ///
    /// # Arguments
    ///
    /// * `prog` - The program
    ///
    /// # Returns
    ///
    /// The sizing.
    fn prog_sizing(
        prog: &crate::nfa::Program,
    ) -> crate::matcher::MatchSizing {
        crate::matcher::MatchSizing::for_program(
            prog.insts().len() as u64,
            prog.horns() as u64,
        )
    }

    /// Work out what the script's matcher needs for the expects and
    /// matches in the clauses. The interact's own programs run on the
    /// matchers of its room, which resolving it sizes.
    ///
    /// # Returns
    ///
    /// The sizing.
    pub(crate) fn match_sizing(&self) -> crate::matcher::MatchSizing {
        let mut sizing = crate::matcher::MatchSizing::default();
        for block in self.blocks() {
            sizing.combine(&block.match_sizing());
        }
        sizing
    }

    /// Run the interact.
    ///
    /// # Arguments
    ///
    /// * `expectb` - The running script
    ///
    /// # Errors
    ///
    /// Returns an error if the I/O object can't be used for it, a read or
    /// write fails, or a clause's command fails, or an exit or a return
    /// unwinding.
    pub(crate) fn run(
        &self,
        expectb: &mut crate::Expectb,
    ) -> Result<(), ExpectbExecutorError> {
        if let Some(slot) = self.value_slot {
            expectb.set_value(slot, crate::value::Value::NoneValue);
        }
        let mut room = expectb
            .take_interact_room()
            .ok_or(ExpectbExecutorError::CantInteract)?;
        let result = self.session(expectb, &mut room);
        expectb.put_interact_room(room);
        result
    }

    /// The session itself, with its room.
    ///
    /// # Arguments
    ///
    /// * `expectb` - The running script
    /// * `room`    - The room it needs
    ///
    /// # Errors
    ///
    /// As run().
    fn session(
        &self,
        expectb: &mut crate::Expectb,
        room: &mut InteractRoom,
    ) -> Result<(), ExpectbExecutorError> {
        use std::time::Instant;
        let io_fd =
            expectb.io_fd().ok_or(ExpectbExecutorError::CantInteract)?;
        let person = Person::find(expectb.io_is_stdio())?;
        let anycase = self.options.anycase || expectb.anycase();
        let newline = expectb.io_enter_is_newline();
        let _ = std::io::stdout().flush();
        let mut raw = RawMode::enter(person.input)?;
        room.input.start(&self.input_prog);
        room.output.start(&self.output_prog);
        room.held.clear();
        room.window_count = 0;
        // Where what is held starts, counted as the input matcher counts
        let mut held_from: u64 = 0;
        let (mut typed_at, mut typed_len) = (0, 0);
        let fresh = || self.options.within.map(|t| Instant::now() + t);
        let mut deadline = fresh();

        loop {
            // What the I/O object has sent and the session hasn't shown
            if let Some((horn, len)) =
                self.show(expectb, room, &person, anycase)?
            {
                room.take_matched(len);
                let w = &self.outputs[horn];
                expectb.store_bytes(
                    w.name.slot,
                    crate::BytesKind::Bytes,
                    &room.matched,
                );
                room.output.start(&self.output_prog);
                if self.body(expectb, &mut raw, &person, &w.cmds)? {
                    return Ok(());
                }
                deadline = fresh();
                continue;
            }

            // What the person has typed and the session hasn't looked at
            if typed_at < typed_len {
                let hit = self.typed(
                    expectb,
                    room,
                    &mut held_from,
                    &mut typed_at,
                    typed_len,
                    anycase,
                )?;
                if let Some(horn) = hit {
                    let w = &self.inputs[horn];
                    expectb.store_bytes(
                        w.name.slot,
                        crate::BytesKind::Bytes,
                        &room.matched,
                    );
                    if self.body(expectb, &mut raw, &person, &w.cmds)? {
                        return Ok(());
                    }
                    deadline = fresh();
                }
                continue;
            }

            let wait = match deadline {
                None => -1,
                Some(d) => d
                    .saturating_duration_since(Instant::now())
                    .as_millis()
                    .min(i32::MAX as u128) as i32,
            };
            let mut fds = [
                PollFd::new(person.input, PollFlags::POLLIN),
                PollFd::new(io_fd, PollFlags::POLLIN),
            ];
            let ready = match poll(&mut fds, wait) {
                Err(Errno::EINTR) => continue,
                Err(e) => return Err(std::io::Error::from(e).into()),
                Ok(ready) => ready,
            };
            if ready == 0 {
                // Nothing came from either side in time
                if let Some(end) = &self.timeout {
                    if let Some(name) = &end.name {
                        expectb.store_bytes(
                            name.slot,
                            crate::BytesKind::Timeout,
                            &[],
                        );
                    }
                    if self.body(expectb, &mut raw, &person, &end.cmds)? {
                        return Ok(());
                    }
                }
                deadline = fresh();
                continue;
            }
            let came = |fd: &PollFd| {
                fd.revents().is_some_and(|r| {
                    r.intersects(
                        PollFlags::POLLIN
                            | PollFlags::POLLHUP
                            | PollFlags::POLLERR,
                    )
                })
            };
            if came(&fds[1]) {
                deadline = fresh();
                let timeout = Some(Duration::from_millis(1));
                if expectb.read_input(timeout, false)? == crate::Read::Eof {
                    // What the person typed and is still held goes on
                    expectb.io_send(&room.held)?;
                    room.held.clear();
                    if let Some(end) = &self.eof {
                        if let Some(name) = &end.name {
                            expectb.store_bytes(
                                name.slot,
                                crate::BytesKind::Eof,
                                &[],
                            );
                        }
                        self.body(expectb, &mut raw, &person, &end.cmds)?;
                    }
                    return Ok(());
                }
            }
            if came(&fds[0]) {
                deadline = fresh();
                let n = match nix::unistd::read(person.input, &mut room.typed) {
                    Err(Errno::EINTR) => continue,
                    Err(e) => return Err(std::io::Error::from(e).into()),
                    Ok(n) => n,
                };
                if n == 0 {
                    // The person can type no more, so the script goes on
                    expectb.io_send(&room.held)?;
                    room.held.clear();
                    return Ok(());
                }
                // In raw mode Enter is a return; a program on a pipe wants
                // the newline a pseudo-terminal would have made of it
                if raw.is_some() && newline {
                    for byte in &mut room.typed[..n] {
                        if *byte == b'\r' {
                            *byte = b'\n';
                        }
                    }
                }
                (typed_at, typed_len) = (0, n);
            }
        }
    }

    /// Show the person what the I/O object has sent, up to the end of the
    /// first match of an output clause's pattern, if any.
    ///
    /// # Arguments
    ///
    /// * `expectb` - The running script
    /// * `room`    - The session's room
    /// * `person`  - The person
    /// * `anycase` - True for letters to match in either case
    ///
    /// # Returns
    ///
    /// The clause that matched and the length of its match, if one did.
    ///
    /// # Errors
    ///
    /// Returns an error if showing it fails.
    fn show(
        &self,
        expectb: &mut crate::Expectb,
        room: &mut InteractRoom,
        person: &Person,
        anycase: bool,
    ) -> Result<Option<(usize, usize)>, ExpectbExecutorError> {
        let data = expectb.unused_input();
        if data.is_empty() {
            return Ok(None);
        }
        let mut shown = data.len();
        let mut hit = None;
        if !self.outputs.is_empty() {
            for (i, &byte) in data.iter().enumerate() {
                room.output.step(&self.output_prog, byte, anycase);
                room.keep(byte);
                if room.output.has_match(&self.output_prog) {
                    let horn = room.output.outcome(&self.output_prog, false);
                    let horn = horn.winner.unwrap_or(0);
                    let start = room.output.match_start(horn).unwrap_or(0);
                    let end = room.output.match_len(horn).unwrap_or(0);
                    hit = Some((horn, (end - start) as usize));
                    shown = i + 1;
                    break;
                }
            }
        }
        person.show(&data[..shown])?;
        expectb.use_input(shown);
        Ok(hit)
    }

    /// Look at what the person typed, sending on what can no longer match
    /// an input clause's pattern and holding back the rest, up to the end
    /// of the first match, which is taken out of what is sent and put in
    /// the room's matched.
    ///
    /// # Arguments
    ///
    /// * `expectb`   - The running script
    /// * `room`      - The session's room
    /// * `held_from` - Where what is held starts, as the matcher counts
    /// * `at`        - The next byte typed to look at
    /// * `len`       - How many were typed
    /// * `anycase`   - True for letters to match in either case
    ///
    /// # Returns
    ///
    /// The clause that matched, if one did.
    ///
    /// # Errors
    ///
    /// Returns an error if sending to the I/O object fails.
    fn typed(
        &self,
        expectb: &mut crate::Expectb,
        room: &mut InteractRoom,
        held_from: &mut u64,
        at: &mut usize,
        len: usize,
        anycase: bool,
    ) -> Result<Option<usize>, ExpectbExecutorError> {
        if self.inputs.is_empty() {
            expectb.io_send(&room.typed[*at..len])?;
            *at = len;
            return Ok(None);
        }
        let prog = &self.input_prog;
        while *at < len {
            let byte = room.typed[*at];
            *at += 1;
            room.input.step(prog, byte, anycase);
            if room.held.len() == room.held.capacity() {
                // Never reached while the patterns' longest matches bound
                // what is held, but never grow
                expectb.io_send(&room.held[..1])?;
                room.held.remove(0);
                *held_from += 1;
            }
            room.held.push(byte);
            if room.input.has_match(prog) {
                let horn = room.input.outcome(prog, false).winner.unwrap_or(0);
                let start = room.input.match_start(horn).unwrap_or(0);
                let end = room.input.match_len(horn).unwrap_or(0);
                let from = (start.saturating_sub(*held_from) as usize)
                    .min(room.held.len());
                let to =
                    ((end - *held_from) as usize).clamp(from, room.held.len());
                expectb.io_send(&room.held[..from])?;
                room.matched.clear();
                let matched = &room.held[from..to];
                room.matched.extend_from_slice(matched);
                room.held.clear();
                room.input.start(prog);
                *held_from = 0;
                return Ok(Some(horn));
            }
            // What no thread can still match is sent on
            let earliest = room.input.earliest_start();
            if earliest > *held_from {
                let n = ((earliest - *held_from) as usize).min(room.held.len());
                expectb.io_send(&room.held[..n])?;
                room.held.drain(..n);
                *held_from += n as u64;
            }
        }
        Ok(None)
    }

    /// Run a clause's commands with the terminal as it was, then put it
    /// back in raw mode.
    ///
    /// # Arguments
    ///
    /// * `expectb` - The running script
    /// * `raw`     - The terminal's raw mode, if it is a terminal
    /// * `person`  - The person
    /// * `cmds`    - The commands
    ///
    /// # Returns
    ///
    /// True if a break left the interact.
    ///
    /// # Errors
    ///
    /// Returns an error if a command fails, or an exit or a return
    /// unwinding.
    fn body(
        &self,
        expectb: &mut crate::Expectb,
        raw: &mut Option<RawMode>,
        person: &Person,
        cmds: &crate::cmd::Cmds,
    ) -> Result<bool, ExpectbExecutorError> {
        *raw = None;
        let left = cmds.execute(expectb);
        let _ = std::io::stdout().flush();
        *raw = RawMode::enter(person.input)?;
        left
    }
}

/// Write a block of commands in braces, as the other commands write
/// theirs: `{}` when it is empty.
///
/// # Arguments
///
/// * `f`    - Where to write
/// * `cmds` - The block
///
/// # Errors
///
/// Returns an error if the writing fails.
fn write_block(
    f: &mut std::fmt::Formatter<'_>,
    cmds: &crate::cmd::Cmds,
) -> std::fmt::Result {
    match cmds.len() {
        0 => write!(f, "{{}}"),
        _ => write!(f, "{{ {} }}", cmds),
    }
}

impl std::fmt::Display for Interact {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "interact")?;
        if let Some(within) = self.options.within {
            write!(f, " within ({})", within.as_secs_f64())?;
        }
        if self.options.anycase {
            write!(f, " anycase")?;
        }
        let ends = [("timeout", &self.timeout), ("eof", &self.eof)];
        let empty = self.inputs.is_empty()
            && self.outputs.is_empty()
            && ends.iter().all(|(_, e)| e.is_none());
        if empty {
            return write!(f, ";");
        }
        write!(f, " {{")?;
        for (side, watches) in
            [("input", &self.inputs), ("output", &self.outputs)]
        {
            for w in watches {
                write!(f, " {}({}) {} ", side, w.name, w.pattern)?;
                write_block(f, &w.cmds)?;
            }
        }
        for (word, end) in ends {
            if let Some(end) = end {
                write!(f, " {}", word)?;
                if let Some(name) = &end.name {
                    write!(f, "({})", name)?;
                }
                write!(f, " ")?;
                write_block(f, &end.cmds)?;
            }
        }
        write!(f, " }}")
    }
}

impl crate::cmd::Cmd for Interact {
    /// Its room is made by Expectb::new; its clauses answer for
    /// themselves
    fn runs_without_allocating(&self) -> bool {
        true
    }

    fn execute(
        &self,
        expectb: &mut crate::Expectb,
    ) -> Result<bool, ExpectbExecutorError> {
        self.run(expectb)?;
        Ok(false)
    }

    fn resolve(&mut self, r: &mut crate::resolve::Resolver) {
        self.resolve_interact(r, None);
    }

    fn match_sizing(&self) -> crate::matcher::MatchSizing {
        Interact::match_sizing(self)
    }

    fn blocks(&self) -> Vec<&crate::cmd::Cmds> {
        Interact::blocks(self)
    }
}
