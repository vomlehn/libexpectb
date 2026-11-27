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
	script = eb_script_parse("expect \"hello\" hex [0d 0a]; send \"ok\";", 0);
	check(script != NULL, "good script parses");
	check(eb_script_match_memory(script) > 0, "match memory");
	eb_options_init(&options);
	options.log_user = 0;
	check(eb_run(script, "file", args, 2, &options) == EB_OK, "run");
	check(strcmp(read_file(out, got, sizeof(got)), "ok") == 0, "reply");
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

	/* Overriding a variable warns, or is an error, as the options say */
	{
		eb_variable host = { "host", { EB_VALUE_BYTES, "h", 1, 0 } };
		eb_parse_options parse;

		eb_parse_options_init(&parse);
		script = eb_script_parse_with("$host = \"x\";", &parse,
					      &host, 1);
		check(script && strcmp(eb_script_warnings(script), "") == 0,
		      "overriding allowed");
		eb_script_free(script);
		parse.overrides = EB_OVERRIDES_WARN;
		script = eb_script_parse_with("$host = \"x\";", &parse,
					      &host, 1);
		check(script && strstr(eb_script_warnings(script),
				       "$host overrides") != NULL,
		      "overriding warns");
		eb_script_free(script);
		parse.overrides = EB_OVERRIDES_ERROR;
		check(eb_script_parse_with("$host = \"x\";", &parse,
					   &host, 1) == NULL &&
		      strstr(eb_error(), "$host overrides") != NULL,
		      "overriding is an error");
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
