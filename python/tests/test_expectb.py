"""Test the Python interface to libexpectb, running scripts on files in a
directory of the test's own, which is removed afterwards."""

import os
import tempfile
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
        script = expectb.Script('expect "hello" hex [0d 0a]; send "ok";')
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

    def test_overrides(self):
        """Overriding a variable warns, or is an error, if asked."""
        text = '$host = "x";'
        given = {"host": "h"}
        self.assertEqual(expectb.Script(text, variables=given).warnings, [])
        warned = expectb.Script(text, variables=given, overrides="warn")
        self.assertEqual(len(warned.warnings), 1)
        self.assertIn("$host overrides", warned.warnings[0])
        with self.assertRaisesRegex(expectb.Error, "overrides"):
            expectb.Script(text, variables=given, overrides="error")
        with self.assertRaises(ValueError):
            expectb.Script(text, overrides="maybe")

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

    def test_exit_failure(self):
        """exit failure is a result, not an exception."""
        script = expectb.Script("exit failure;")
        self.assertFalse(script.run("file", [self.input]))

    def test_errors(self):
        """An I/O object that can't be opened raises expectb.Error."""
        script = expectb.Script("send hex [00];")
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
