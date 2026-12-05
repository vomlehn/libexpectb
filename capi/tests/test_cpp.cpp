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

	// A syntax error is an exception
	try {
		expectb::Script bad("expect");
		check(false, "bad script parses");
	} catch (const expectb::Error &e) {
		check(std::string(e.what()).find("Parse error") !=
		      std::string::npos, "parse error message");
	}

	expectb::Options options;
	options.log_user = false;
	expectb::Script script("expect \"hello\" 0x[0d 0a]; send \"ok\";");
	check(script.match_memory() > 0, "match memory");
	check(script.run("file", {in, out}, options), "run");
	std::stringstream got;
	got << std::ifstream(out).rdbuf();
	check(got.str() == "ok", "reply");

	// Checked without running: what an expect keeps allocates nothing,
	// unless it has no limit
	expectb::Script kept("$l = expect \"hello\";");
	kept.check(options);
	try {
		expectb::Options unbounded = options;
		unbounded.match_max = -1;
		kept.check(unbounded);
		check(false, "check unbounded");
	} catch (const expectb::Error &e) {
		check(std::string(e.what()).find("line 1") != std::string::npos,
		      "check unbounded message");
	}

	check(!expectb::Script("exit failure;").run("file", {in}, options),
	      "exit failure");

	expectb::Script with("if $n == 2 { send $host; }",
			     { expectb::Variable::bytes("host", "ok2"),
			       expectb::Variable::number("$n", 2) });
	check(with.run("file", {in, out}, options), "run with variables");
	std::stringstream sent;
	sent << std::ifstream(out).rdbuf();
	check(sent.str() == "ok2", "variable sent");
	try {
		script.run("serial", {in}, options);
		check(false, "unknown I/O type runs");
	} catch (const expectb::Error &e) {
		check(std::string(e.what()).find("Unknown I/O type") !=
		      std::string::npos, "unknown I/O type message");
	}

	// Functions the program gives, and an XTCE document
	{
		// Each gives its longest result, so that a script calling it
		// runs under the default, EB_MEM_ALLOC_PARSING_ONLY
		std::vector<expectb::Function> functions = {
			{ "twice", { EB_ARG_VALUE }, 1, 8,
			  [](const std::vector<expectb::Arg> &args) {
				  return args[0].bytes + args[0].bytes;
			  },
			  nullptr },
			{ "throws", {}, 0, 0,
			  [](const std::vector<expectb::Arg> &) -> std::string {
				  throw std::runtime_error("thrown");
			  },
			  nullptr },
		};
		expectb::Xtce xtce(
			"<SpaceSystem "
			"xmlns=\"http://www.omg.org/spec/XTCE/20250214\" "
			"name=\"M\"><TelemetryMetaData><ParameterTypeSet>"
			"<IntegerParameterType name=\"W\" signed=\"false\">"
			"<IntegerDataEncoding sizeInBits=\"8\"/>"
			"</IntegerParameterType></ParameterTypeSet>"
			"<ParameterSet><Parameter name=\"N\" "
			"parameterTypeRef=\"W\"/></ParameterSet>"
			"<ContainerSet><SequenceContainer name=\"Msg\">"
			"<EntryList><ParameterRefEntry parameterRef=\"N\"/>"
			"</EntryList></SequenceContainer></ContainerSet>"
			"</TelemetryMetaData></SpaceSystem>");
		eb_parse_options parse;
		eb_parse_options_init(&parse);
		expectb::Script calls(
			"$m: /M/Msg = { N = 0x41; }; "
			"send call twice($m); send call twice(\"b\");",
			{}, parse, functions, &xtce);
		check(calls.run("file", {in, out}, options),
		      "run with functions and XTCE");
		std::stringstream both;
		both << std::ifstream(out).rdbuf();
		check(both.str() == "AAbb", "functions and XTCE");
		expectb::Script throws("call throws();", {}, parse, functions,
				       nullptr);
		try {
			throws.run("file", {in, out}, options);
			check(false, "a function that throws succeeds");
		} catch (const expectb::Error &e) {
			check(std::string(e.what()).find("thrown") !=
			      std::string::npos, "a function that throws");
		}
	}

	// A function that gives true or false, which a condition tests
	{
		bool latest = false;
		expectb::Function flips{ "flips", {}, 0, 0, nullptr, nullptr };
		flips.condition = [&latest](const std::vector<expectb::Arg> &) {
			latest = !latest;
			return latest;
		};
		eb_parse_options parse;
		eb_parse_options_init(&parse);
		expectb::Script tests(
			"if call flips() { send \"t\"; } "
			"if !call flips() { send \"f\"; }",
			{}, parse, { flips }, nullptr);
		check(tests.run("file", {in, out}, options),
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
