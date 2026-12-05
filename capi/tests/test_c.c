/**
 * @file test_c.c
 * Test the C interface to libexpectb, running scripts on files in a
 * directory of the test's own, which it removes.
 */

#define _DEFAULT_SOURCE
#include <expectb.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

/** The number of checks that failed */
static int failures;

/**
 * Report a check that failed.
 *
 * @param ok	True if the check passed
 * @param what	What was checked
 */
static void check(int ok, const char *what)
{
	if (!ok) {
		fprintf(stderr, "FAILED: %s\n", what);
		failures++;
	}
}

/** A small XTCE document: a container /M/Msg of a 16-bit Seq and two
 *  bytes of Data */
static const char xtce_text[] =
	"<SpaceSystem xmlns=\"http://www.omg.org/spec/XTCE/20250214\" "
	"name=\"M\"><TelemetryMetaData><ParameterTypeSet>"
	"<IntegerParameterType name=\"W\" signed=\"false\">"
	"<IntegerDataEncoding sizeInBits=\"16\"/></IntegerParameterType>"
	"<BinaryParameterType name=\"B\"><BinaryDataEncoding><SizeInBits>"
	"<FixedValue>16</FixedValue></SizeInBits></BinaryDataEncoding>"
	"</BinaryParameterType></ParameterTypeSet><ParameterSet>"
	"<Parameter name=\"Seq\" parameterTypeRef=\"W\"/>"
	"<Parameter name=\"Data\" parameterTypeRef=\"B\"/></ParameterSet>"
	"<ContainerSet><SequenceContainer name=\"Msg\"><EntryList>"
	"<ParameterRefEntry parameterRef=\"Seq\"/>"
	"<ParameterRefEntry parameterRef=\"Data\"/></EntryList>"
	"</SequenceContainer></ContainerSet></TelemetryMetaData>"
	"</SpaceSystem>";

/**
 * A function scripts call as shout(value, word): the value's bytes, in
 * upper case when the word is up, then the function's data, a string.
 *
 * @param data		The string to end with
 * @param args		The arguments
 * @param nargs		The number of arguments
 * @param result	Where the result goes
 * @return		0
 */
static int shout(void *data, const eb_value *args, size_t nargs,
		 eb_result *result)
{
	const char *bytes = args[0].bytes;
	int up = nargs > 1 && args[1].kind == EB_VALUE_WORD &&
		 args[1].len == 2 && memcmp(args[1].bytes, "up", 2) == 0;
	size_t i;

	for (i = 0; i < args[0].len; i++) {
		char c = up && bytes[i] >= 'a' && bytes[i] <= 'z' ?
				 (char)(bytes[i] - 'a' + 'A') :
				 bytes[i];
		eb_result_write(result, &c, 1);
	}
	eb_result_write(result, data, strlen(data));
	return 0;
}

/**
 * A function that always fails.
 *
 * @param data		Unused
 * @param args		Unused
 * @param nargs		Unused
 * @param result	Where the reason goes
 * @return		1
 */
static int fails(void *data, const eb_value *args, size_t nargs,
		 eb_result *result)
{
	(void)data;
	(void)args;
	(void)nargs;
	eb_result_error(result, "it was told to");
	return 1;
}

/**
 * Give true or false by turns, as a function that a condition tests.
 *
 * @param data		A bool, the latest result
 * @param args		Its arguments, none
 * @param nargs		The number of arguments
 * @param result	Where its result goes
 * @return		0
 */
static int flips(void *data, const eb_value *args, size_t nargs,
		 eb_result *result)
{
	bool *latest = data;

	(void)args;
	(void)nargs;
	*latest = !*latest;
	return eb_result_bool(result, *latest);
}

/**
 * Write a file.
 *
 * @param path	The file
 * @param text	What to write
 */
static void write_file(const char *path, const char *text)
{
	FILE *f = fopen(path, "w");

	fputs(text, f);
	fclose(f);
}

/**
 * Read a small file.
 *
 * @param path	The file
 * @param buf	Room for its contents
 * @param size	The size of buf
 * @return	buf, holding the contents as a string
 */
static char *read_file(const char *path, char *buf, size_t size)
{
	FILE *f = fopen(path, "r");
	size_t n = f ? fread(buf, 1, size - 1, f) : 0;

	if (f)
		fclose(f);
	buf[n] = '\0';
	return buf;
}

int main(void)
{
	char dir[] = "/tmp/libexpectb-capi-XXXXXX";
	char in[64], out[64], got[64];
	const char *args[2];
	eb_options options;
	eb_script *script;

	if (!mkdtemp(dir)) {
		perror("mkdtemp");
		return 1;
	}
	snprintf(in, sizeof(in), "%s/in", dir);
	snprintf(out, sizeof(out), "%s/out", dir);
	write_file(in, "hello\r\n");
	args[0] = in;
	args[1] = out;

	/* A syntax error is reported, with nothing run */
	check(eb_script_parse("expect", 0) == NULL, "bad script parses");
	check(strstr(eb_error(), "Parse error") != NULL, "parse error message");

	/* A script that matches the input and sends a reply */
	script = eb_script_parse("expect \"hello\" 0x[0d 0a]; send \"ok\";", 0);
	check(script != NULL, "good script parses");
	check(eb_script_match_memory(script) > 0, "match memory");
	eb_options_init(&options);
	check(options.stack_check, "the stack is checked by default");
	options.log_user = false;
	check(eb_run(script, "file", args, 2, &options) == EB_OK, "run");
	check(strcmp(read_file(out, got, sizeof(got)), "ok") == 0, "reply");

	eb_script_free(script);

	/* Checked without running: what an expect keeps allocates nothing,
	 * unless it has no limit */
	script = eb_script_parse("$l = expect \"hello\";", 0);
	check(eb_script_check(script, NULL) == EB_OK, "check");
	options.match_max = -1;
	check(eb_script_check(script, &options) == EB_ERROR &&
	      strstr(eb_error(), "line 1") != NULL, "check unbounded");
	options.match_max = 2000;
	eb_script_free(script);

	/* The script starts with the variables it is given */
	{
		eb_variable variables[] = {
			{ "host", { EB_VALUE_BYTES, "ok2", 3, 0 } },
			{ "$n", { EB_VALUE_NUMBER, NULL, 0, 2 } },
		};

		script = eb_script_parse_with(
			"if $n == 2 { send $host; }", NULL, variables, 2);
		check(script != NULL, "script with variables parses");
		check(eb_run(script, "file", args, 2, &options) == EB_OK,
		      "run with variables");
		check(strcmp(read_file(out, got, sizeof(got)), "ok2") == 0,
		      "variable sent");
		eb_script_free(script);

		variables[0].name = "no-name";
		check(eb_script_parse_with("", NULL, variables, 1) == NULL,
		      "bad variable name");
		variables[0].name = "host";
		variables[0].value.kind = 99;
		check(eb_script_parse_with("", NULL, variables, 1) == NULL,
		      "bad variable kind");
		variables[0].value.kind = EB_VALUE_BYTES;
	}

	/* A procedure that calls itself is an error, unless the options
	 * allow it */
	{
		eb_parse_options parse;

		eb_parse_options_init(&parse);
		check(eb_script_parse_with("fn f() { call f(); }", &parse,
					   NULL, 0) == NULL &&
		      strstr(eb_error(), "recursion") != NULL,
		      "recursion is an error");
		parse.recursion = EB_RECURSION_WARN;
		script = eb_script_parse_with("fn f() { call f(); }", &parse,
					      NULL, 0);
		check(script && strstr(eb_script_warnings(script),
				       "recursion") != NULL,
		      "recursion warns");
		eb_script_free(script);
		parse.recursion = 7;
		check(eb_script_parse_with("", &parse, NULL, 0) == NULL,
		      "a recursion setting that isn't one");
	}

	/* A variable given to a script is read-only */
	{
		eb_variable host = { "host", { EB_VALUE_BYTES, "h", 1, 0 } };

		check(eb_script_parse_with("$host = \"x\";", NULL,
					   &host, 1) == NULL &&
		      strstr(eb_error(), "$host is a variable given") != NULL,
		      "changing a variable is an error");
		script = eb_script_parse_with("$h = $host;", NULL, &host, 1);
		check(script != NULL, "reading a variable");
		eb_script_free(script);
	}

	/* Under EB_MEM_ALLOC_PARSING_ONLY, a script that would allocate is
	 * refused, naming the command, and one that wouldn't runs */
	script = eb_script_parse("$x = expect max unbounded .*;", 0);
	options.mem_alloc = EB_MEM_ALLOC_PARSING_ONLY;
	check(eb_run(script, "file", args, 2, &options) == EB_ERROR &&
	      strstr(eb_error(), "assignment to $x") != NULL,
	      "parsing-only refuses an assignment");
	eb_script_free(script);
	script = eb_script_parse("send \"ok3\";", 0);
	check(eb_run(script, "file", args, 2, &options) == EB_OK,
	      "parsing-only runs a send");
	check(strcmp(read_file(out, got, sizeof(got)), "ok3") == 0,
	      "parsing-only send sent");
	eb_script_free(script);
	options.mem_alloc = EB_MEM_ALLOC_ANY;

	/* Functions the program gives, called by the script */
	{
		static const int kinds[] = { EB_ARG_VALUE, EB_ARG_WORD };
		static char bang[] = "!";
		eb_function functions[] = {
			{ "shout", kinds, 2, 1, -1, shout, bang, false },
			{ "fails", kinds, 0, 0, 0, fails, NULL, false },
		};
		eb_parse_options parse;

		eb_parse_options_init(&parse);
		parse.functions = functions;
		parse.function_count = 2;
		script = eb_script_parse_with(
			"$r = call shout(\"ab\", up); send $r; "
			"send call shout(\"c\");",
			&parse, NULL, 0);
		check(script != NULL, "a script with functions parses");
		check(eb_run(script, "file", args, 2, &options) == EB_OK,
		      "a script calling functions runs");
		check(strcmp(read_file(out, got, sizeof(got)), "AB!c!") == 0,
		      "the functions' results");
		eb_script_free(script);
		script = eb_script_parse_with("call fails();", &parse, NULL, 0);
		check(script && eb_run(script, "file", args, 2, &options) ==
					EB_ERROR,
		      "a function that fails");
		check(strstr(eb_error(), "it was told to") != NULL,
		      "a failing function's message");
		eb_script_free(script);
		check(eb_script_parse_with("call nope();", &parse, NULL, 0) ==
			      NULL,
		      "an unknown function");
	}

	/* A function the program gives that gives true or false, which a
	 * condition tests */
	{
		static const int kinds[] = { EB_ARG_VALUE, EB_ARG_WORD };
		static char bang[] = "!";
		static bool latest = false;
		eb_function functions[] = {
			{ "flips", NULL, 0, 0, 0, flips, &latest, true },
			{ "wrong", kinds, 2, 1, 0, shout, bang, true },
		};
		eb_parse_options parse;

		eb_parse_options_init(&parse);
		parse.functions = functions;
		parse.function_count = 2;
		script = eb_script_parse_with(
			"if call flips() { send \"t\"; } "
			"$f = call flips(); if !$f { send \"f\"; } "
			"if call flips() == true { send \"t\"; }",
			&parse, NULL, 0);
		check(script != NULL, "a script with a boolean function");
		check(eb_run(script, "file", args, 2, &options) == EB_OK,
		      "a script calling a boolean function runs");
		check(strcmp(read_file(out, got, sizeof(got)), "tft") == 0,
		      "a boolean function's results");
		eb_script_free(script);
		/* A boolean function that writes bytes gives nothing */
		script = eb_script_parse_with("if call wrong(\"x\") { }",
					      &parse, NULL, 0);
		check(script && eb_run(script, "file", args, 2, &options) ==
					EB_ERROR,
		      "a boolean function that gives no true or false");
		check(strstr(eb_error(), "eb_result_bool") != NULL,
		      "its message names eb_result_bool");
		eb_script_free(script);
	}

	/* A script that uses an XTCE document's containers */
	{
		eb_xtce *xtce = eb_xtce_parse(xtce_text, strlen(xtce_text));
		eb_parse_options parse;

		check(xtce != NULL, "an XTCE document parses");
		eb_parse_options_init(&parse);
		parse.xtce = xtce;
		script = eb_script_parse_with(
			"$m: /M/Msg = { Seq = 0x4142; Data = \"cd\"; }; "
			"send $m; send $m.Data;",
			&parse, NULL, 0);
		eb_xtce_free(xtce);
		check(script != NULL, "a script with XTCE parses");
		check(eb_run(script, "file", args, 2, &options) == EB_OK,
		      "a script with XTCE runs");
		check(strcmp(read_file(out, got, sizeof(got)), "ABcdcd") == 0,
		      "a container packed from its fields");
		check(eb_run(script, "file", args, 2, &options) == EB_OK,
		      "a script with XTCE runs again");
		eb_script_free(script);
		check(eb_xtce_parse("<nope/>", 7) == NULL,
		      "a document that isn't XTCE");
		/* Without one, an XTCE name is an error */
		check(eb_script_parse_with("${/M/Seq} = 1;", NULL, NULL, 0) ==
			      NULL,
		      "XTCE with no document");
		check(strstr(eb_error(), "no XTCE document") != NULL,
		      "the message for XTCE with no document");
	}

	/* exit failure is a status, not an error */
	script = eb_script_parse("exit failure;", 0);
	check(eb_run(script, "file", args, 1, &options) == EB_FAILURE,
	      "exit failure");

	/* An I/O object that can't be opened is an error, with a message */
	check(eb_run(script, "serial", args, 1, NULL) == EB_ERROR,
	      "unknown I/O type");
	check(strstr(eb_error(), "Unknown I/O type") != NULL,
	      "unknown I/O type message");
	eb_script_free(script);

	unlink(in);
	unlink(out);
	rmdir(dir);
	if (failures)
		return 1;
	printf("C interface: all checks passed\n");
	return 0;
}
