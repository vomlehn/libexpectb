/**
 * @file test_cpp.cpp
 * Test the C++ interface to libexpectb, from the same header as C,
 * running scripts on files in a directory of the test's own, which it
 * removes.
 */

#include <expectb.h>
#include <cstdio>
#include <cstdlib>
#include <fstream>
#include <iostream>
#include <sstream>
#include <unistd.h>

/** The number of checks that failed */
static int failures;

/**
 * Report a check that failed.
 *
 * @param ok	True if the check passed
 * @param what	What was checked
 */
static void check(bool ok, const char *what)
{
	if (!ok) {
		std::cerr << "FAILED: " << what << "\n";
		failures++;
	}
}

/**
 * Check a status's code, showing its text if it is wrong.
 *
 * @param status	The status
 * @param code		The code it should have
 * @param what		What was checked
 */
static void check_status(const eb_status &status, int code, const char *what)
{
	if (status.code != code) {
		std::cerr << "FAILED: " << what << ": " << expectb::text(status)
			  << "\n";
		failures++;
	}
}

int main()
{
	char dir[] = "/tmp/libexpectb-cpp-XXXXXX";

	if (!mkdtemp(dir)) {
		std::perror("mkdtemp");
		return 1;
	}
	std::string in = std::string(dir) + "/in";
	std::string out = std::string(dir) + "/out";
	std::ofstream(in) << "hello\r\n";

	// A syntax error is a status, at its place, with its text
	expectb::Script bad;
	eb_status status = bad.parse("send \"a\";\n  send send;");
	check_status(status, EB_ERR_SYNTAX, "a syntax error");
	check(status.line == 2 && status.column == 8,
	      "a syntax error's place");
	check(expectb::text(status) ==
		      "a syntax error in the script: line 2, column 8",
	      "a syntax error's text");

	expectb::Options options;
	options.log_user = false;
	expectb::Script script;
	check_status(script.parse("expect \"hello\" 0x[0d 0a]; send \"ok\";"),
		     EB_OK, "parse");
	check(script.match_memory() > 0, "match memory");
	check_status(script.run("file", {in, out}, options), EB_OK, "run");
	std::stringstream got;
	got << std::ifstream(out).rdbuf();
	check(got.str() == "ok", "reply");

	// Checked without running: what an expect keeps allocates nothing,
	// unless it has no limit
	expectb::Script kept;
	kept.parse("$l = expect \"hello\";");
	check_status(kept.check(options), EB_OK, "check");
	expectb::Options unbounded = options;
	unbounded.match_max = -1;
	status = kept.check(unbounded);
	check_status(status, EB_ERR_ALLOCATION, "check unbounded");
	check(status.line == 1, "check unbounded's line");

	expectb::Script failing;
	failing.parse("exit failure;");
	check_status(failing.run("file", {in}, options), EB_FAILURE,
		     "exit failure");

	expectb::Script with;
	check_status(with.parse("if $n == 2 { send $host; }",
				{ expectb::Variable::bytes("host", "ok2"),
				  expectb::Variable::number("$n", 2) }),
		     EB_OK, "parse with variables");
	check_status(with.run("file", {in, out}, options), EB_OK,
		     "run with variables");
	std::stringstream sent;
	sent << std::ifstream(out).rdbuf();
	check(sent.str() == "ok2", "variable sent");
	check_status(script.run("serial", {in}, options), EB_ERR_IO_SPEC,
		     "unknown I/O type");

	// Functions the program gives, and an XTCE document
	{
		// Each gives its longest result, so that a script calling it
		// runs under the default, EB_MEM_ALLOC_PARSING_ONLY
		std::vector<expectb::Function> functions = {
			{ "twice", { EB_ARG_VALUE }, 1, 8,
			  [](const std::vector<expectb::Arg> &args,
			     std::string &result) {
				  result = args[0].bytes + args[0].bytes;
				  return 0;
			  },
			  nullptr },
			{ "fails", {}, 0, 0,
			  [](const std::vector<expectb::Arg> &,
			     std::string &) { return 3; },
			  nullptr },
		};
		expectb::Xtce xtce;
		check_status(
			xtce.parse(
				"m.xtce",
				"<SpaceSystem xmlns="
				"\"http://www.omg.org/spec/XTCE/20250214\" "
				"name=\"M\"><TelemetryMetaData>"
				"<ParameterTypeSet>"
				"<IntegerParameterType name=\"W\" "
				"signed=\"false\">"
				"<IntegerDataEncoding sizeInBits=\"8\"/>"
				"</IntegerParameterType></ParameterTypeSet>"
				"<ParameterSet><Parameter name=\"N\" "
				"parameterTypeRef=\"W\"/></ParameterSet>"
				"<ContainerSet><SequenceContainer name=\"Msg\">"
				"<EntryList><ParameterRefEntry "
				"parameterRef=\"N\"/></EntryList>"
				"</SequenceContainer></ContainerSet>"
				"</TelemetryMetaData></SpaceSystem>"),
			EB_OK, "an XTCE document");
		eb_parse_options parse;
		eb_parse_options_init(&parse);
		expectb::Script calls;
		check_status(calls.parse("$m: /M/Msg = { N = 0x41; }; "
					 "send call twice($m); "
					 "send call twice(\"b\");",
					 {}, parse, functions, &xtce),
			     EB_OK, "parse with functions and XTCE");
		check_status(calls.run("file", {in, out}, options), EB_OK,
			     "run with functions and XTCE");
		std::stringstream both;
		both << std::ifstream(out).rdbuf();
		check(both.str() == "AAbb", "functions and XTCE");
		expectb::Script fails;
		fails.parse("call fails();", {}, parse, functions, nullptr);
		check_status(fails.run("file", {in, out}, options),
			     EB_ERR_FUNCTION, "a function that fails");
		// A document that isn't XTCE is named by the name given
		expectb::Xtce nope;
		status = nope.parse("nope.xtce", "<nope/>");
		check_status(status, EB_ERR_XTCE_READ, "not XTCE");
		check(std::string(status.document) == "nope.xtce" &&
			      nope.c() == nullptr,
		      "not XTCE's name");
		// A point XTCE leaves open is read as a reading given says,
		// and an unknown reading is an error
		const std::string open =
			"<SpaceSystem xmlns="
			"\"http://www.omg.org/spec/XTCE/20250214\" "
			"name=\"E\"><TelemetryMetaData><ParameterTypeSet>"
			"<EnumeratedParameterType name=\"T\">"
			"<IntegerDataEncoding sizeInBits=\"8\"/>"
			"<EnumerationList><Enumeration value=\"0\" "
			"label=\"OFF\"/></EnumerationList>"
			"</EnumeratedParameterType></ParameterTypeSet>"
			"<ParameterSet><Parameter name=\"P\" "
			"parameterTypeRef=\"T\"/></ParameterSet>"
			"<ContainerSet><SequenceContainer name=\"C\">"
			"<EntryList><ParameterRefEntry parameterRef=\"P\"/>"
			"</EntryList></SequenceContainer></ContainerSet>"
			"</TelemetryMetaData></SpaceSystem>";
		expectb::Xtce read;
		check_status(read.parse("open.xtce", open,
					"unlisted-enum:runtime-error"),
			     EB_OK, "an open point read as given");
		check(read.c() != nullptr, "an open point's document");
		expectb::Xtce bad;
		status = bad.parse("open.xtce", open, "no-such-issue:reject");
		check(status.code == EB_ERR_OPTION && status.argument == 4,
		      "an unknown reading is an error");
	}

	// A function that gives true or false, which a condition tests
	{
		bool latest = false;
		expectb::Function flips{ "flips", {}, 0, 0, nullptr, nullptr };
		flips.condition = [&latest](const std::vector<expectb::Arg> &,
					    bool &result) {
			latest = !latest;
			result = latest;
			return 0;
		};
		eb_parse_options parse;
		eb_parse_options_init(&parse);
		expectb::Script tests;
		tests.parse("if call flips() { send \"t\"; } "
			    "if !call flips() { send \"f\"; }",
			    {}, parse, { flips }, nullptr);
		check_status(tests.run("file", {in, out}, options), EB_OK,
			     "run with a boolean function");
		std::stringstream both;
		both << std::ifstream(out).rdbuf();
		check(both.str() == "tf", "a boolean function's results");
	}

	unlink(in.c_str());
	unlink(out.c_str());
	rmdir(dir);
	if (failures)
		return 1;
	std::cout << "C++ interface: all checks passed\n";
	return 0;
}
