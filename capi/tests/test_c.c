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

/**
 * Check a status's code and line, showing its text if they are wrong.
 *
 * @param status	The status
 * @param code		The code it should have
 * @param line		The line it should give, or 0 for none
 * @param what		What was checked
 */
static void check_status(eb_status status, int code, uint32_t line,
			 const char *what)
{
	char text[256];

	if (status.code != code || status.line != line) {
		eb_status_text(status, text, sizeof(text));
		fprintf(stderr, "FAILED: %s: code %d, line %u: %s\n", what,
			status.code, (unsigned)status.line, text);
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

/** An XTCE document with an active part, a set of algorithms, at line 2,
 *  column 1 */
static const char active_text[] =
	"<SpaceSystem xmlns=\"http://www.omg.org/spec/XTCE/20250214\" "
	"name=\"A\"><TelemetryMetaData>\n"
	"<AlgorithmSet/></TelemetryMetaData></SpaceSystem>";

/** An XTCE document with a point XTCE leaves open: an 8-bit
 *  enumeration whose one label leaves other values unlisted */
static const char open_text[] =
	"<SpaceSystem xmlns=\"http://www.omg.org/spec/XTCE/20250214\" "
	"name=\"E\"><TelemetryMetaData><ParameterTypeSet>"
	"<EnumeratedParameterType name=\"T\">"
	"<IntegerDataEncoding sizeInBits=\"8\"/><EnumerationList>"
	"<Enumeration value=\"0\" label=\"OFF\"/></EnumerationList>"
	"</EnumeratedParameterType></ParameterTypeSet><ParameterSet>"
	"<Parameter name=\"P\" parameterTypeRef=\"T\"/></ParameterSet>"
	"<ContainerSet><SequenceContainer name=\"C\"><EntryList>"
	"<ParameterRefEntry parameterRef=\"P\"/></EntryList>"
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
 * @param result	Unused
 * @return		1
 */
static int fails(void *data, const eb_value *args, size_t nargs,
		 eb_result *result)
{
	(void)data;
	(void)args;
	(void)nargs;
	(void)result;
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
	return eb_result_bool(result, *latest).code;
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
	eb_status status;
	char text[128];
	size_t len;

	if (!mkdtemp(dir)) {
		perror("mkdtemp");
		return 1;
	}
	snprintf(in, sizeof(in), "%s/in", dir);
	snprintf(out, sizeof(out), "%s/out", dir);
	write_file(in, "hello\r\n");
	args[0] = in;
	args[1] = out;

	/* A syntax error is reported at its place, with nothing made */
	script = NULL;
	status = eb_script_parse("send \"a\";\n  send send;", 0, &script);
	check_status(status, EB_ERR_SYNTAX, 2, "a syntax error");
	check(status.column == 8, "a syntax error's column");
	check(script == NULL, "nothing made for a syntax error");
	/* Its text says what and where, cut short to fit, as snprintf()
	 * does, and counted with no buffer */
	len = eb_status_text(status, text, sizeof(text));
	check(strcmp(text, "a syntax error in the script: line 2, "
			   "column 8") == 0,
	      "a syntax error's text");
	check(eb_status_text(status, NULL, 0) == len, "text counted");
	check(eb_status_text(status, text, 9) == len &&
		      strcmp(text, "a syntax") == 0,
	      "text cut short");
	/* A NULL argument is named */
	status = eb_script_parse(NULL, 0, &script);
	check_status(status, EB_ERR_ARGUMENT, 0, "a NULL script text");
	check(status.argument == 1, "the NULL argument");
	status = eb_script_parse("send \"a\";", 0, NULL);
	check(status.code == EB_ERR_ARGUMENT && status.argument == 3,
	      "no place for the script");

	/* A script that matches the input and sends a reply */
	status = eb_script_parse("expect \"hello\" 0x[0d 0a]; send \"ok\";",
				 0, &script);
	check_status(status, EB_OK, 0, "good script parses");
	check(eb_script_match_memory(script) > 0, "match memory");
	eb_options_init(&options);
	check(options.stack_check, "the stack is checked by default");
	options.log_user = false;
	check_status(eb_run(script, "file", args, 2, &options), EB_OK, 0,
		     "run");
	check(strcmp(read_file(out, got, sizeof(got)), "ok") == 0, "reply");
	eb_script_free(script);

	/* A command that fails gives its line, inside a block too */
	eb_script_parse("send \"a\";\nloop {\n    expect ^ \"x\";\n}", 0,
			&script);
	check_status(eb_run(script, "file", args, 2, &options),
		     EB_ERR_EXPECT_MISMATCH, 3, "a command's line");
	eb_script_free(script);

	/* Checked without running: what an expect keeps allocates nothing,
	 * unless it has no limit */
	eb_script_parse("send \"a\";\n$l = expect \"hello\";", 0, &script);
	check_status(eb_script_check(script, NULL), EB_OK, 0, "check");
	options.match_max = -1;
	options.mem_alloc = EB_MEM_ALLOC_PARSING_ONLY;
	check_status(eb_script_check(script, &options), EB_ERR_ALLOCATION, 2,
		     "check unbounded");
	options.match_max = 2000;
	options.timeout = 1e300;
	status = eb_script_check(script, &options);
	check(status.code == EB_ERR_OPTION && status.argument == 2 &&
		      strcmp(status.field, "timeout") == 0,
	      "an option that isn't one");
	options.timeout = 10;
	eb_script_free(script);

	/* The script starts with the variables it is given */
	{
		eb_variable variables[] = {
			{ "host", { EB_VALUE_BYTES, "ok2", 3, 0 } },
			{ "$n", { EB_VALUE_NUMBER, NULL, 0, 2 } },
		};

		status = eb_script_parse_with("if $n == 2 { send $host; }",
					      NULL, variables, 2, &script);
		check_status(status, EB_OK, 0, "script with variables parses");
		check_status(eb_run(script, "file", args, 2, &options), EB_OK,
			     0, "run with variables");
		check(strcmp(read_file(out, got, sizeof(got)), "ok2") == 0,
		      "variable sent");
		eb_script_free(script);

		variables[1].name = "no-name";
		status = eb_script_parse_with("", NULL, variables, 2, &script);
		check(status.code == EB_ERR_VARIABLE &&
			      status.argument == 3 && status.index == 2,
		      "bad variable name");
		variables[1].name = "$n";
		variables[1].value.kind = 99;
		status = eb_script_parse_with("", NULL, variables, 2, &script);
		check(status.code == EB_ERR_ARGUMENT &&
			      status.argument == 3 && status.index == 2 &&
			      strcmp(status.field, "kind") == 0,
		      "bad variable kind");
		variables[1].value.kind = EB_VALUE_NUMBER;
	}

	/* A procedure that calls itself is an error, unless the options
	 * allow it */
	{
		eb_parse_options parse;

		eb_parse_options_init(&parse);
		check_status(eb_script_parse_with("\nfn f() { call f(); }",
						  &parse, NULL, 0, &script),
			     EB_ERR_SCRIPT, 2, "recursion is an error");
		parse.recursion = EB_RECURSION_WARN;
		status = eb_script_parse_with("fn f() { call f(); }", &parse,
					      NULL, 0, &script);
		check(status.code == EB_OK &&
			      strstr(eb_script_warnings(script),
				     "recursion") != NULL,
		      "recursion warns");
		eb_script_free(script);
		parse.recursion = 7;
		status = eb_script_parse_with("", &parse, NULL, 0, &script);
		check(status.code == EB_ERR_OPTION && status.argument == 2 &&
			      strcmp(status.field, "recursion") == 0,
		      "a recursion setting that isn't one");
	}

	/* A variable given to a script is read-only */
	{
		eb_variable host = { "host", { EB_VALUE_BYTES, "h", 1, 0 } };

		check_status(eb_script_parse_with("$host = \"x\";", NULL,
						  &host, 1, &script),
			     EB_ERR_SCRIPT, 1,
			     "changing a variable is an error");
		status = eb_script_parse_with("$h = $host;", NULL, &host, 1,
					      &script);
		check_status(status, EB_OK, 0, "reading a variable");
		eb_script_free(script);
	}

	/* Under EB_MEM_ALLOC_PARSING_ONLY, a script that would allocate is
	 * refused, at the command, and one that wouldn't runs */
	eb_script_parse("send \"a\";\n$x = expect max unbounded .*;", 0,
			&script);
	check_status(eb_run(script, "file", args, 2, &options),
		     EB_ERR_ALLOCATION, 2, "parsing-only refuses an assignment");
	eb_script_free(script);
	eb_script_parse("send \"ok3\";", 0, &script);
	check_status(eb_run(script, "file", args, 2, &options), EB_OK, 0,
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
		status = eb_script_parse_with(
			"$r = call shout(\"ab\", up); send $r; "
			"send call shout(\"c\");",
			&parse, NULL, 0, &script);
		check_status(status, EB_OK, 0,
			     "a script with functions parses");
		check_status(eb_run(script, "file", args, 2, &options), EB_OK,
			     0, "a script calling functions runs");
		check(strcmp(read_file(out, got, sizeof(got)), "AB!c!") == 0,
		      "the functions' results");
		eb_script_free(script);
		eb_script_parse_with("send \"a\";\ncall fails();", &parse, NULL,
				     0, &script);
		check_status(eb_run(script, "file", args, 2, &options),
			     EB_ERR_FUNCTION, 2, "a function that fails");
		eb_script_free(script);
		check_status(eb_script_parse_with("call nope();", &parse,
						  NULL, 0, &script),
			     EB_ERR_SCRIPT, 1, "an unknown function");
		/* A function given wrongly is named */
		functions[1].body = NULL;
		status = eb_script_parse_with("", &parse, NULL, 0, &script);
		check(status.code == EB_ERR_FUNCTION_DEF &&
			      status.argument == 2 && status.index == 2 &&
			      strcmp(status.field, "body") == 0,
		      "a function with no body");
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
		status = eb_script_parse_with(
			"if call flips() { send \"t\"; } "
			"$f = call flips(); if !$f { send \"f\"; } "
			"if call flips() == true { send \"t\"; }",
			&parse, NULL, 0, &script);
		check_status(status, EB_OK, 0,
			     "a script with a boolean function");
		check_status(eb_run(script, "file", args, 2, &options), EB_OK,
			     0, "a script calling a boolean function runs");
		check(strcmp(read_file(out, got, sizeof(got)), "tft") == 0,
		      "a boolean function's results");
		eb_script_free(script);
		/* A boolean function that writes bytes gives nothing */
		eb_script_parse_with("if call wrong(\"x\") { }", &parse, NULL,
				     0, &script);
		check_status(eb_run(script, "file", args, 2, &options),
			     EB_ERR_FUNCTION, 1,
			     "a boolean function that gives no true or false");
		eb_script_free(script);
	}

	/* A script that uses an XTCE document's containers */
	{
		static const char name[] = "m.xtce";
		eb_xtce *xtce = NULL;
		eb_parse_options parse;

		check_status(eb_xtce_parse(name, xtce_text, strlen(xtce_text),
					   &xtce),
			     EB_OK, 0, "an XTCE document parses");
		eb_parse_options_init(&parse);
		parse.xtce = xtce;
		status = eb_script_parse_with(
			"$m: /M/Msg = { Seq = 0x4142; Data = \"cd\"; }; "
			"send $m; send $m.Data;",
			&parse, NULL, 0, &script);
		eb_xtce_free(xtce);
		check_status(status, EB_OK, 0, "a script with XTCE parses");
		check_status(eb_run(script, "file", args, 2, &options), EB_OK,
			     0, "a script with XTCE runs");
		check(strcmp(read_file(out, got, sizeof(got)), "ABcdcd") == 0,
		      "a container packed from its fields");
		check_status(eb_run(script, "file", args, 2, &options), EB_OK,
			     0, "a script with XTCE runs again");
		eb_script_free(script);
		/* A document that isn't XTCE is named as the program named it */
		xtce = NULL;
		status = eb_xtce_parse(name, "<nope/>", 7, &xtce);
		check(status.code == EB_ERR_XTCE_READ &&
			      status.document == name && xtce == NULL,
		      "a document that isn't XTCE");
		eb_status_text(status, text, sizeof(text));
		check(strstr(text, ": m.xtce") != NULL,
		      "a document's name in the text");
		/* So is one with an active part, at its line and column */
		status = eb_xtce_parse(name, active_text, strlen(active_text),
				       &xtce);
		check(status.code == EB_ERR_XTCE_UNSUPPORTED &&
			      status.document == name && status.line == 2 &&
			      status.column == 1,
		      "an XTCE document with an active part");
		/* A point XTCE leaves open is refused, unless a reading of
		 * it is given */
		status = eb_xtce_parse(name, open_text, strlen(open_text),
				       &xtce);
		check(status.code == EB_ERR_XTCE_UNSUPPORTED &&
			      status.document == name && status.line == 1 &&
			      status.column > 1,
		      "an open point is refused by default, at its place");
		xtce = NULL;
		check_status(eb_xtce_parse_with(name, open_text,
						strlen(open_text),
						"unlisted-enum:runtime-error",
						NULL, &xtce),
			     EB_OK, 0, "an open point read as given");
		check(xtce != NULL, "an open point's document");
		eb_xtce_free(xtce);
		status = eb_xtce_parse_with(name, open_text, strlen(open_text),
					    "no-such-issue:reject", NULL,
					    &xtce);
		check(status.code == EB_ERR_OPTION && status.argument == 4,
		      "an unknown issue");
		/* A boolean is true or false in a script, never text */
		status = eb_xtce_parse_with(name, open_text, strlen(open_text),
					    "boolean-value:string", NULL,
					    &xtce);
		check(status.code == EB_ERR_OPTION && status.argument == 4,
		      "a boolean read as text");
		status = eb_xtce_parse_with(name, open_text, strlen(open_text),
					    NULL, "no-such:thing", &xtce);
		check(status.code == EB_ERR_OPTION && status.argument == 5,
		      "an unknown implementation");
		/* Without one, an XTCE name is an error */
		check_status(eb_script_parse_with("${/M/Seq} = 1;", NULL, NULL,
						  0, &script),
			     EB_ERR_SCRIPT, 1, "XTCE with no document");
	}

	/* exit failure is a status, not an error */
	eb_script_parse("exit failure;", 0, &script);
	check_status(eb_run(script, "file", args, 1, &options), EB_FAILURE, 0,
		     "exit failure");

	/* An I/O object that can't be opened is an error */
	check_status(eb_run(script, "serial", args, 1, NULL), EB_ERR_IO_SPEC,
		     0, "unknown I/O type");
	status = eb_run(script, "file", NULL, 1, NULL);
	check(status.code == EB_ERR_ARGUMENT && status.argument == 3,
	      "NULL I/O arguments");
	eb_script_free(script);

	unlink(in);
	unlink(out);
	rmdir(dir);
	if (failures)
		return 1;
	printf("C interface: all checks passed\n");
	return 0;
}
