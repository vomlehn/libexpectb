"""Test the Python interface to libexpectb, running scripts on files in a
directory of the test's own, which is removed afterwards."""

import os
import tempfile
import threading
import unittest

import expectb


class TestExpectb(unittest.TestCase):
    """Parse and run scripts through the expectb package."""

    def setUp(self):
        """Make a directory with an input file, removed after the test."""
        self.dir = tempfile.TemporaryDirectory(prefix="libexpectb-python-")
        self.input = os.path.join(self.dir.name, "in")
        self.output = os.path.join(self.dir.name, "out")
        with open(self.input, "wb") as f:
            f.write(b"hello\r\n")

    def tearDown(self):
        """Remove the test's directory."""
        self.dir.cleanup()

    def test_syntax_error(self):
        """A script that doesn't parse raises expectb.Error."""
        with self.assertRaisesRegex(expectb.Error, "Parse error"):
            expectb.Script("expect")

    def test_run(self):
        """A script matches the input and writes its reply."""
        script = expectb.Script('expect "hello" 0x[0d 0a]; send "ok";')
        self.assertGreater(script.match_memory, 0)
        self.assertTrue(
            script.run("file", [self.input, self.output], log_user=False))
        with open(self.output, "rb") as f:
            self.assertEqual(f.read(), b"ok")

    def test_variables(self):
        """The script starts with the variables it is given."""
        script = expectb.Script(
            "if $n == 2 { send $host $b; }",
            variables={"host": "ok", "$n": 2, "b": b"\x01"})
        self.assertEqual(script.warnings, [])
        self.assertTrue(script.run("file", [self.input, self.output],
                                   log_user=False))
        with open(self.output, "rb") as f:
            self.assertEqual(f.read(), b"ok\x01")
        with self.assertRaises(TypeError):
            expectb.Script("", variables={"x": [1]})
        with self.assertRaisesRegex(expectb.Error, "isn't a name"):
            expectb.Script("", variables={"1x": None})

    def test_recursion(self):
        """A procedure that calls itself is an error, unless allowed."""
        text = "fn f() { call f(); }"
        with self.assertRaisesRegex(expectb.Error, "recursion"):
            expectb.Script(text)
        warned = expectb.Script(text, recursion="warn")
        self.assertIn("recursion", warned.warnings[0])
        self.assertEqual(expectb.Script(text, recursion="allow").warnings, [])
        with self.assertRaises(ValueError):
            expectb.Script(text, recursion="maybe")

    def test_variables_read_only(self):
        """A variable given to a script can be read, not changed."""
        given = {"host": "h"}
        self.assertEqual(
            expectb.Script("$h = $host;", variables=given).warnings, []
        )
        with self.assertRaisesRegex(expectb.Error, "variable given"):
            expectb.Script('$host = "x";', variables=given)

    def test_mem_alloc(self):
        """Under parsing-only, a script that would allocate is refused."""
        with self.assertRaisesRegex(expectb.Error, "assignment to \\$x"):
            expectb.Script('$x = expect max unbounded .*;').run(
                "file", [self.input, self.output], mem_alloc="parsing-only")
        self.assertTrue(expectb.Script('send "ok";').run(
            "file", [self.input, self.output], log_user=False,
            mem_alloc="parsing-only"))
        with self.assertRaises(ValueError):
            expectb.Script("").run("file", [self.input], mem_alloc="never")

    def test_check(self):
        """A script is checked without running: a value kept with no
        limit would allocate under parsing-only."""
        kept = expectb.Script('$l = expect "hello";')
        kept.check()
        with self.assertRaisesRegex(expectb.Error, "line 1"):
            kept.check(match_max=None)
        kept.check(match_max=None, mem_alloc="any")
        with self.assertRaises(ValueError):
            kept.check(mem_alloc="never")

    def test_stack_check(self):
        """The stack check at each call can be left out."""
        script = expectb.Script(
            'fn f($n: u8) { if $n > 0 { call f($n - 1); } } call f(3);',
            recursion="allow")
        self.assertTrue(script.run("file", [self.input, self.output],
                                   mem_alloc="any", stack_check=False))
        self.assertTrue(script.run("file", [self.input, self.output],
                                   mem_alloc="any"))

    def test_exit_failure(self):
        """exit failure is a result, not an exception."""
        script = expectb.Script("exit failure;")
        self.assertFalse(script.run("file", [self.input]))

    def test_errors(self):
        """An I/O object that can't be opened raises expectb.Error."""
        script = expectb.Script("send 0x[00];")
        with self.assertRaisesRegex(expectb.Error, "Unknown I/O type"):
            script.run("serial", [self.input])
        with self.assertRaisesRegex(expectb.Error, "timeout"):
            script.run("file", [self.input], timeout=0)

    def test_memory_limit(self):
        """max_match_memory limits a script, or None removes the limit."""
        big = "expect .{4000};" * 10
        with self.assertRaisesRegex(expectb.Error, "more than"):
            expectb.Script(big)
        self.assertGreater(
            expectb.Script(big, max_match_memory=None).match_memory, 65536)


if __name__ == "__main__":
    unittest.main()


#: A small XTCE document: a container /M/Msg of a 16-bit Seq and two
#: bytes of Data
XTCE = """<SpaceSystem xmlns="http://www.omg.org/spec/XTCE/20250214" name="M">
  <TelemetryMetaData>
    <ParameterTypeSet>
      <IntegerParameterType name="W" signed="false">
        <IntegerDataEncoding sizeInBits="16"/>
      </IntegerParameterType>
      <BinaryParameterType name="B">
        <BinaryDataEncoding>
          <SizeInBits><FixedValue>16</FixedValue></SizeInBits>
        </BinaryDataEncoding>
      </BinaryParameterType>
    </ParameterTypeSet>
    <ParameterSet>
      <Parameter name="Seq" parameterTypeRef="W"/>
      <Parameter name="Data" parameterTypeRef="B"/>
    </ParameterSet>
    <ContainerSet>
      <SequenceContainer name="Msg">
        <EntryList>
          <ParameterRefEntry parameterRef="Seq"/>
          <ParameterRefEntry parameterRef="Data"/>
        </EntryList>
      </SequenceContainer>
    </ContainerSet>
  </TelemetryMetaData>
</SpaceSystem>"""


class TestFunctionsAndXtce(unittest.TestCase):
    """Functions Python gives scripts, and XTCE documents they use."""

    def setUp(self):
        """Make a directory with an input file, removed after the test."""
        self.dir = tempfile.TemporaryDirectory(prefix="libexpectb-python-")
        self.input = os.path.join(self.dir.name, "in")
        self.output = os.path.join(self.dir.name, "out")
        with open(self.input, "wb") as f:
            f.write(b"hello\r\n")

    def tearDown(self):
        """Remove the test's directory."""
        self.dir.cleanup()

    def sent(self, script):
        """Run a script, and give what it sent.

        Args:
            script: The script, parsed.

        Returns:
            The bytes it sent.
        """
        self.assertTrue(
            script.run("file", [self.input, self.output], log_user=False))
        with open(self.output, "rb") as f:
            return f.read()

    def test_functions(self):
        """A script calls functions Python gives it."""
        def shout(value, word="down"):
            return value.upper() if word == "up" else value

        # Each gives its longest result, so that the script runs under
        # the default, mem_alloc="parsing-only"
        script = expectb.Script(
            'send call twice("ab"); send call shout("cd", up); '
            'send call shout("ef");',
            functions={
                "twice": expectb.Function(lambda v: v + v, args=["value"],
                                          max_len=8),
                "shout": expectb.Function(shout, args=["value", "word"],
                                          min_args=1, max_len=8),
            })
        self.assertEqual(self.sent(script), b"ababCDef")

    def test_function_fails(self):
        """A function that raises makes its call fail."""
        def fails():
            raise RuntimeError("told to")

        script = expectb.Script(
            "call fails();",
            functions={"fails": expectb.Function(fails, max_len=0)})
        with self.assertRaisesRegex(expectb.Error, "told to"):
            script.run("file", [self.input, self.output], log_user=False)
        with self.assertRaisesRegex(ValueError, "value"):
            expectb.Function(fails, args=["number"])

    def test_bool_function(self):
        """A function that gives True or False is tested by a condition."""
        latest = [False]

        def flips():
            latest[0] = not latest[0]
            return latest[0]

        script = expectb.Script(
            'if call flips() { send "t"; } '
            'if !call flips() { send "f"; } '
            'if call wrong() { send "w"; }',
            functions={
                "flips": expectb.Function(flips, boolean=True),
                "wrong": expectb.Function(lambda: b"x", boolean=True),
            })
        with self.assertRaisesRegex(expectb.Error, "True or False"):
            script.run("file", [self.input, self.output], log_user=False)
        with open(self.output, "rb") as f:
            self.assertEqual(f.read(), b"tf")

    def test_xtce(self):
        """A script builds a container of an XTCE document's."""
        xtce = expectb.Xtce(XTCE)
        script = expectb.Script(
            '$m: /M/Msg = { Seq = 0x4142; Data = "cd"; }; send $m; '
            "send $m.Data;",
            xtce=xtce)
        self.assertEqual(self.sent(script), b"ABcdcd")
        self.assertEqual(self.sent(script), b"ABcdcd")
        # A document's messages call it by its name, or by "<string>"
        with self.assertRaisesRegex(expectb.Error, "^nope.xtce: "):
            expectb.Xtce("<nope/>", "nope.xtce")
        with self.assertRaisesRegex(expectb.Error, "^<string>: "):
            expectb.Xtce("<nope/>")
        with self.assertRaisesRegex(expectb.Error, "no XTCE document"):
            expectb.Script("${/M/Seq} = 1;")

    def test_xtce_as(self):
        """as converts what was received to an XTCE type, and back."""
        with open(self.input, "wb") as f:
            f.write(b"\x00\x29")
        script = expectb.Script(
            "$r = expect within 1 .{2}; "
            "${/M/Seq} = ($r as u16be + 1) as /M/W; send ${/M/Seq}; "
            "$h = ${/M/Seq} as u8; send $h; "
            "$w: /M/W = (${/M/Seq} as i32 * 2) as /M/W; send $w;",
            xtce=expectb.Xtce(XTCE))
        self.assertEqual(self.sent(script), b"\x00\x2a\x2a\x00\x54")
        with self.assertRaisesRegex(expectb.Error, "/M/Nope"):
            expectb.Script("$x = 1 as /M/Nope;", xtce=expectb.Xtce(XTCE))

    def test_threads(self):
        """A script and an XTCE document made on one thread are used on
        another."""
        xtce = expectb.Xtce(XTCE)
        script = expectb.Script(
            '$m: /M/Msg = { Seq = 0x4142; Data = "cd"; }; send $m;',
            xtce=xtce)
        got = []
        thread = threading.Thread(target=lambda: got.append(self.sent(script)))
        thread.start()
        thread.join()
        self.assertEqual(got, [b"ABcd"])
        made = []
        thread = threading.Thread(
            target=lambda: made.append(expectb.Script("${/M/Seq} = 1;",
                                                      xtce=xtce)))
        thread.start()
        thread.join()
        self.assertEqual(self.sent(made[0]), b"")
