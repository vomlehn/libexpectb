/**
 * @file expectb.h
 * The C and C++ interface to libexpectb, which runs expectb scripts: link
 * with -lexpectb.
 *
 * A program parses a script once, with eb_script_parse(), and runs it as
 * often as it likes with eb_run(), each time on an I/O object written as
 * on expectb's command line, such as "socket:inet,stream,tcp" with the
 * argument "127.0.0.1:9999", or "tty:115200:8n1" with "/dev/ttyUSB0". See
 * expectb(1) for scripts and I/O objects, and libexpectb(3) for this
 * interface.
 *
 * Each call that can fail returns an eb_status: a code, and where the
 * error is, as far as that is known. What a call makes is given through
 * an out-parameter. eb_status_text() makes text from a status, into the
 * caller's buffer. Nothing about a call is kept for a later one to fetch.
 *
 * This one header serves both languages. Its declarations are C11, which
 * also compiles as C++; for C++, the classes at the end, in the namespace
 * expectb, wrap them, freeing what they own. They return the same
 * eb_status, and throw nothing, so a program may be built without
 * exceptions.
 */

#ifndef EXPECTB_H
#define EXPECTB_H

#include <stddef.h>
#include <stdbool.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/**
 * What a status says: success, the script's failure, or the kind of
 * error. They are in the order a program meets them: its arguments, then
 * parsing, then XTCE, then the I/O object, then running.
 */
typedef enum eb_code {
	/** It succeeded; for eb_run(), the script succeeded */
	EB_OK = 0,
	/** The script ran "exit failure", which is how it ended, not an
	 *  error */
	EB_FAILURE = 1,
	/** An argument is NULL, or isn't one the call takes; argument says
	 *  which, and index which element of an array argument */
	EB_ERR_ARGUMENT = 2,
	/** A string argument isn't UTF-8 */
	EB_ERR_NOT_UTF8 = 3,
	/** A field of an options struct isn't one of its values; field
	 *  names it */
	EB_ERR_OPTION = 4,
	/** A function the program gives is wrong: no name, no body, an
	 *  argument kind that isn't one, or a name that can't be used;
	 *  index says which, and field what */
	EB_ERR_FUNCTION_DEF = 5,
	/** A variable's name isn't one a script could use; index says
	 *  which */
	EB_ERR_VARIABLE = 6,
	/** The script has a syntax error, at line and column */
	EB_ERR_SYNTAX = 7,
	/** The script uses a name that isn't bound, calls something
	 *  wrongly, or has a capture with no limit, at line, the first of
	 *  them */
	EB_ERR_SCRIPT = 8,
	/** The script's matching needs more memory than its limit; line is
	 *  the command that needs the most */
	EB_ERR_MATCH_MEMORY = 9,
	/** An XTCE document isn't XTCE, isn't well-formed XML, or can't be
	 *  read */
	EB_ERR_XTCE_READ = 10,
	/** An XTCE document has something expectb or tcs-xtce doesn't
	 *  support, such as an active part */
	EB_ERR_XTCE_UNSUPPORTED = 11,
	/** An XTCE document has a mistake in it */
	EB_ERR_XTCE_INVALID = 12,
	/** An XTCE document defines something in terms of itself */
	EB_ERR_XTCE_CYCLE = 13,
	/** An XTCE document can't be read, for a reason this version of
	 *  libexpectb doesn't know */
	EB_ERR_XTCE = 14,
	/** The I/O type, its attributes or its arguments aren't ones
	 *  expectb takes */
	EB_ERR_IO_SPEC = 15,
	/** The I/O object couldn't be opened: a file, a connection, an
	 *  address */
	EB_ERR_IO_OPEN = 16,
	/** Reading, writing or controlling the I/O object failed */
	EB_ERR_IO = 17,
	/** An expect met what its pattern can't match */
	EB_ERR_EXPECT_MISMATCH = 18,
	/** An expect's time ran out, or its reads did */
	EB_ERR_EXPECT_TIMEOUT = 19,
	/** More came than an expect keeps */
	EB_ERR_EXPECT_OVERRUN = 20,
	/** A function the script called failed */
	EB_ERR_FUNCTION = 21,
	/** Under EB_MEM_ALLOC_PARSING_ONLY, something would allocate while
	 *  the script runs */
	EB_ERR_ALLOCATION = 22,
	/** Another error running the script, at line */
	EB_ERR_RUN = 23,
	/** A bug in libexpectb */
	EB_ERR_INTERNAL = 24,
} eb_code;

/**
 * What a call gives back: whether it succeeded, and if not, what kind of
 * error it met and where, as far as that is known. It holds no message:
 * eb_status_text() makes one from it.
 */
typedef struct eb_status {
	/** EB_OK, EB_FAILURE, or the kind of error: an eb_code */
	int code;
	/** The argument of the call the error is in, from 1, or 0 */
	uint32_t argument;
	/** The element of that argument, an array, the error is in, from
	 *  1, or 0 */
	uint32_t index;
	/** The field of a struct the error is in, as "timeout", or NULL; a
	 *  string that is never freed */
	const char *field;
	/** The name of the XTCE document the error is in, the very string
	 *  the program gave eb_xtce_parse(), or NULL */
	const char *document;
	/** The line of the script or document the error is at, from 1, or
	 *  0 */
	uint32_t line;
	/** The column, in characters, from 1, or 0 */
	uint32_t column;
} eb_status;

/**
 * Make text saying what a status says, into the caller's buffer, as
 * snprintf() does: what fits, ended with a NUL.
 *
 * @param status	The status
 * @param buf		The buffer, or NULL to only count
 * @param len		Its size, in bytes
 * @return		The length of the whole text, not counting the NUL;
 *			the text was cut short if this is len or more
 */
size_t eb_status_text(eb_status status, char *buf, size_t len);

/**
 * The settings for running a script, which a program sets as expectb's
 * command line options do. eb_options_init() sets their defaults.
 */
typedef struct eb_options {
	/** The size of a read, or 0 for the I/O object's default, as -m */
	size_t read_size;
	/** The seconds one expect or match waits, or a negative number to
	 *  wait forever, as -t */
	double timeout;
	/** The most reads one expect or match may issue, or a negative
	 *  number for no limit, as -r */
	int64_t max_retries;
	/** True to copy what is read to standard output, as
	 *  log_user true */
	bool log_user;
	/** True to print each command on standard error as it runs, as
	 *  -v */
	bool verbose;
	/** True to connect the terminal to the I/O object once a script
	 *  has run to its end, as --interact */
	bool interact;
	/** When memory may be allocated: EB_MEM_ALLOC_PARSING_ONLY, the
	 *  default, as --mem-alloc=parsing-only, under which a script whose
	 *  commands or I/O object would allocate while it runs is refused,
	 *  or EB_MEM_ALLOC_ANY; the run itself isn't checked */
	int mem_alloc;
	/** The most an expect or match keeps of what came, unless it gives
	 *  its own max, or a negative number for no limit, as --match-max */
	int64_t match_max;
	/** The longest line expect_tty and expect_tty_secret take, unless
	 *  they give their own max, 2000 by default, or a negative number
	 *  for no limit, as --expect-tty-max */
	int64_t expect_tty_max;
	/** True, the default, to check at each call of a procedure that
	 *  the stack of the thread running the script has room for it, so
	 *  that calls nested too deep fail rather than overflow the stack;
	 *  false to leave the check out, as --stack-check=false */
	bool stack_check;
} eb_options;

/** Memory may be allocated at any time. */
#define EB_MEM_ALLOC_ANY		0
/** Memory may only be allocated until the script starts running. */
#define EB_MEM_ALLOC_PARSING_ONLY	1

/** What an eb_value holds: the kinds of value a script's own variable
 *  can hold, but a pattern. */
typedef enum eb_value_kind {
	/** Bytes, in bytes and len */
	EB_VALUE_BYTES = 0,
	/** A number, in number */
	EB_VALUE_NUMBER = 1,
	/** No value, as "none" */
	EB_VALUE_NONE = 2,
	/** Nothing matched, after the bytes in bytes and len, as "nomatch" */
	EB_VALUE_NOMATCH = 3,
	/** The time ran out, after the bytes in bytes and len, as
	 *  "timeout" */
	EB_VALUE_TIMEOUT = 4,
	/** The input ended, after the bytes in bytes and len, as "eof" */
	EB_VALUE_EOF = 5,
	/** A word given to a function, such as be or le, in bytes and len */
	EB_VALUE_WORD = 6,
	/** More came than the command keeps, the bytes in bytes and len, as
	 *  "overrun" */
	EB_VALUE_OVERRUN = 7,
} eb_value_kind;

/** A value, as a variable of a script holds. */
typedef struct eb_value {
	/** What it holds, an eb_value_kind */
	int kind;
	/** Its bytes, for the kinds that have them; may be NULL if len
	 *  is 0 */
	const void *bytes;
	/** The number of bytes */
	size_t len;
	/** Its number, for EB_VALUE_NUMBER */
	double number;
} eb_value;

/** A variable a script starts with, as if it began by setting it. */
typedef struct eb_variable {
	/** Its name, which the script writes with a "$" in front; the "$"
	 *  may be given or not */
	const char *name;
	/** The value it starts with */
	eb_value value;
} eb_variable;

/** A parsed script, ready to run any number of times, from any number of
 *  threads at once. Runs of a script parsed with XTCE take turns, as it
 *  keeps its XTCE parameters' values from run to run. */
typedef struct eb_script eb_script;

/** An XTCE document, read and resolved by eb_xtce_parse(), which any
 *  number of scripts can be parsed with, from any thread, each keeping
 *  the current values of its parameters apart. */
typedef struct eb_xtce eb_xtce;

/** Where a function puts its result: eb_result_write() gives it bytes,
 *  and eb_result_bool() true or false. */
typedef struct eb_result eb_result;

/** What a procedure that calls itself, directly or through others, is,
 *  when a script is parsed. */
typedef enum eb_recursion {
	/** An error, so the script doesn't parse: the default */
	EB_RECURSION_ERROR = 0,
	/** Allowed, with a warning, which eb_script_warnings() gives */
	EB_RECURSION_WARN = 1,
	/** Allowed; the script then can't run under
	 *  EB_MEM_ALLOC_PARSING_ONLY */
	EB_RECURSION_ALLOW = 2,
} eb_recursion;

/** What a function's argument is. */
typedef enum eb_arg_kind {
	/** A value: strings and names, joined, or a number */
	EB_ARG_VALUE = 0,
	/** A word, such as be or le */
	EB_ARG_WORD = 1,
} eb_arg_kind;

/**
 * The body of a function a program gives scripts. It writes its result
 * with eb_result_write(), or eb_result_bool(), and returns 0; anything
 * else makes the script's call of it fail, with EB_ERR_FUNCTION.
 *
 * @param data		The data the function was given with
 * @param args		Its arguments: a word as EB_VALUE_WORD, a value
 *			of any other kind; their bytes are valid only
 *			until it returns
 * @param nargs		The number of arguments
 * @param result	Where its result goes
 * @return		0 if it succeeded
 */
typedef int (*eb_function_body)(void *data, const eb_value *args,
				size_t nargs, eb_result *result);

/** A function a program gives scripts to call, as call name(...). */
typedef struct eb_function {
	/** Its name */
	const char *name;
	/** The kind of each argument, an eb_arg_kind */
	const int *args;
	/** The number of arguments */
	size_t nargs;
	/** The fewest arguments it takes; those after them are optional */
	size_t min_args;
	/** The longest result it gives, in bytes, or a negative number if
	 *  that can't be known before it runs */
	int64_t max_len;
	/** Its body */
	eb_function_body body;
	/** What its body is given as its data; it and the body must stay
	 *  valid while a script parsed with the function does, and be safe
	 *  to call from whichever thread runs the script, one run at a
	 *  time */
	void *data;
	/** True if it gives true or false, which a condition can test, as
	 *  if call ready() { ... }, with eb_result_bool(), rather than
	 *  bytes; max_len is then ignored */
	bool boolean;
} eb_function;

/** How to parse a script. eb_parse_options_init() sets the defaults. */
typedef struct eb_parse_options {
	/** The most memory, in bytes, its expect and match commands may
	 *  use: 0 for expectb's default of 64K, or a negative number for
	 *  no limit */
	int64_t max_match_memory;
	/** The functions scripts may call besides the built-in ones, or
	 *  NULL; they are copied, but their data isn't */
	const eb_function *functions;
	/** The number of functions */
	size_t function_count;
	/** The XTCE document the script's ${...} names and container types
	 *  come from, from eb_xtce_parse(), or NULL for none, so that the
	 *  script has no XTCE definitions to use */
	const eb_xtce *xtce;
	/** What a procedure that calls itself, directly or through others,
	 *  is: an eb_recursion */
	int recursion;
} eb_parse_options;

/**
 * Read and resolve an XTCE document, for scripts to be parsed with.
 *
 * @param name	The document's name, as its file's path, which a status
 *		points to as its document; it must stay valid while the
 *		status is used
 * @param text	The document's text, UTF-8 or UTF-16
 * @param len	The length of the text, in bytes
 * @param xtce	Where the document goes, to be freed with eb_xtce_free()
 * @return	EB_OK, or the error, with document pointing to name, and
 *		the line and column where they are known
 */
eb_status eb_xtce_parse(const char *name, const char *text, size_t len,
	eb_xtce **xtce);

/**
 * Read and resolve an XTCE document, as eb_xtce_parse() does, reading
 * what XTCE leaves open as tcs-xtce's --resolve-open and
 * --match-implementation options say. By default each point XTCE leaves
 * open that the document relies on is refused, as EB_ERR_XTCE_INVALID or
 * EB_ERR_XTCE_UNSUPPORTED, at the place that relies on it.
 *
 * @param name			The document's name, as for eb_xtce_parse()
 * @param text			The document's text
 * @param len			The length of the text, in bytes
 * @param resolve_open		A comma-separated list of issue:reading, or
 *				all:tcsxtce-0 for tcs-xtce 0's readings; NULL
 *				for none
 * @param match_implementation	A comma-separated list of
 *				departure:implementation, to read as another
 *				implementation does; NULL for none
 * @param xtce			Where the document goes, to be freed with
 *				eb_xtce_free()
 * @return			EB_OK; EB_ERR_OPTION, at argument 4 or 5,
 *				for a value tcs-xtce doesn't take; or as
 *				eb_xtce_parse() returns
 */
eb_status eb_xtce_parse_with(const char *name, const char *text, size_t len,
	const char *resolve_open, const char *match_implementation,
	eb_xtce **xtce);

/**
 * Free an XTCE document. Scripts parsed with it keep what they need of
 * it, so it may be freed before them.
 *
 * @param xtce	The document, or NULL
 */
void eb_xtce_free(eb_xtce *xtce);

/**
 * Give bytes as a function's result, after any it has given already.
 *
 * @param result	The result its body was given
 * @param bytes		The bytes; may be NULL if len is 0
 * @param len		The number of bytes
 * @return		EB_OK, or EB_ERR_ARGUMENT at result if it is NULL
 *			or the function gives true or false, or at bytes
 */
eb_status eb_result_write(eb_result *result, const void *bytes, size_t len);

/**
 * Give true or false as the result of a function whose eb_function has
 * boolean set.
 *
 * @param result	The result its body was given
 * @param truth		The result
 * @return		EB_OK, or EB_ERR_ARGUMENT at result if it is NULL
 *			or the function gives bytes
 */
eb_status eb_result_bool(eb_result *result, bool truth);

/**
 * Set options to their defaults, which are expectb's, and expect(1)'s: the
 * I/O object's read size, a ten-second timeout, no limit on reads,
 * log_user on, no trace or interactive session, 2000 bytes kept of what
 * came and of a line typed, memory allocated only until the script runs
 * (EB_MEM_ALLOC_PARSING_ONLY), and each call's room on the stack
 * checked.
 *
 * @param options	The options to set
 */
void eb_options_init(eb_options *options);

/**
 * Set parse options to their defaults: expectb's limit on the matcher's
 * memory, recursion an error, and no functions or XTCE.
 *
 * @param options	The options to set
 */
void eb_parse_options_init(eb_parse_options *options);

/**
 * Parse a script. All of it is parsed, and every error found, before
 * anything runs.
 *
 * @param text			The script
 * @param max_match_memory	The most memory, in bytes, its expect and
 *				match commands may use: 0 for expectb's
 *				default of 64K, or a negative number for no
 *				limit
 * @param script		Where the script goes, to be freed with
 *				eb_script_free()
 * @return			EB_OK, or the error, at the line and column
 *				of the script where they are known
 */
eb_status eb_script_parse(const char *text, int64_t max_match_memory,
	eb_script **script);

/**
 * Parse a script, with options, that starts with variables already set,
 * as if it began by setting them. A program gives a script what it needs
 * to know, such as a host to log in to, this way. The variables are in a
 * block around the script's own, and are read-only: a script that sets
 * one, or binds its name again, doesn't parse.
 *
 * @param text		The script
 * @param options	How to parse it, or NULL for the defaults
 * @param variables	The variables, or NULL if count is 0
 * @param count		The number of variables
 * @param script	Where the script goes, to be freed with
 *			eb_script_free()
 * @return		EB_OK, or the error: at an argument, a field of
 *			the options, a variable, or a line and column of
 *			the script
 */
eb_status eb_script_parse_with(const char *text,
	const eb_parse_options *options, const eb_variable *variables,
	size_t count, eb_script **script);

/**
 * Give the warnings parsing a script gave.
 *
 * @param script	The script
 * @return		The warnings, one to a line, or an empty string if
 *			there were none; valid until the script is freed
 */
const char *eb_script_warnings(const eb_script *script);

/**
 * Give the memory a script's expect and match commands need.
 *
 * @param script	The script
 * @return		The number of bytes
 */
uint64_t eb_script_match_memory(const eb_script *script);

/**
 * Check, without running a script, that under the options' mem_alloc its
 * commands would allocate nothing while it runs, as expectb -n does. The
 * I/O object isn't checked, as none is opened.
 *
 * @param script	The script
 * @param options	The settings it would run with, or NULL for the
 *			defaults
 * @return		EB_OK if it would allocate nothing, or
 *			EB_ERR_ALLOCATION, at the line of the first command
 *			that would, or another error
 */
eb_status eb_script_check(const eb_script *script,
	const eb_options *options);

/**
 * Free a script.
 *
 * @param script	The script, or NULL
 */
void eb_script_free(eb_script *script);

/**
 * Run a script on an I/O object, which is opened first and closed when
 * the script ends.
 *
 * @param script	The script
 * @param io		The I/O type and its attributes, as
 *			"socket:inet,stream,tcp"
 * @param args		The I/O object's arguments, as "127.0.0.1:9999"
 * @param nargs		The number of arguments
 * @param options	The settings, or NULL for the defaults
 * @return		EB_OK if the script succeeded, EB_FAILURE if it ran
 *			"exit failure", or the error, at the line of the
 *			command that failed where there is one
 */
eb_status eb_run(const eb_script *script, const char *io,
	const char *const *args, size_t nargs, const eb_options *options);

#ifdef __cplusplus
}

#include <functional>
#include <memory>
#include <string>
#include <vector>

/** The C++ interface: classes over the C functions above. They return
 *  the C functions' eb_status, and throw nothing. */
namespace expectb {

/**
 * Give the text of a status, as eb_status_text() makes it.
 *
 * @param status	The status
 * @return		The text
 */
inline std::string text(const eb_status &status)
{
	size_t len = eb_status_text(status, nullptr, 0);
	std::string out(len + 1, '\0');
	eb_status_text(status, &out[0], out.size());
	out.resize(len);
	return out;
}

/** The settings for running a script, with expectb's defaults. */
struct Options : eb_options {
	/**
	 * Make options with the defaults.
	 */
	Options() { eb_options_init(this); }
};

/** A variable a script starts with, holding copies of what it is made
 *  from. */
class Variable {
public:
	/**
	 * Make a variable that holds bytes.
	 *
	 * @param name	Its name, with or without its "$"
	 * @param bytes	The bytes
	 * @return	The variable
	 */
	static Variable bytes(const std::string &name,
			      const std::string &bytes)
	{
		return Variable(name, EB_VALUE_BYTES, bytes, 0);
	}

	/**
	 * Make a variable that holds a number.
	 *
	 * @param name		Its name, with or without its "$"
	 * @param number	The number
	 * @return		The variable
	 */
	static Variable number(const std::string &name, double number)
	{
		return Variable(name, EB_VALUE_NUMBER, "", number);
	}

	/**
	 * Make a variable that holds no value, as "none".
	 *
	 * @param name	Its name, with or without its "$"
	 * @return	The variable
	 */
	static Variable none(const std::string &name)
	{
		return Variable(name, EB_VALUE_NONE, "", 0);
	}

	/**
	 * Give the variable as C has it, valid while this one is.
	 *
	 * @return	The variable
	 */
	eb_variable c() const
	{
		return eb_variable{ name_.c_str(),
				    { kind_, bytes_.data(), bytes_.size(),
				      number_ } };
	}

private:
	/**
	 * Make a variable.
	 *
	 * @param name		Its name
	 * @param kind		What it holds, an eb_value_kind
	 * @param bytes		Its bytes, for the kinds that have them
	 * @param number	Its number, for EB_VALUE_NUMBER
	 */
	Variable(const std::string &name, int kind, const std::string &bytes,
		 double number)
		: name_(name), kind_(kind), bytes_(bytes), number_(number)
	{
	}

	/** Its name */
	std::string name_;
	/** What it holds, an eb_value_kind */
	int kind_;
	/** Its bytes */
	std::string bytes_;
	/** Its number */
	double number_;
};

/** An XTCE document, read and resolved, which frees itself. */
class Xtce {
public:
	/**
	 * Make an empty document, for parse() to read one into.
	 */
	Xtce() : xtce_(nullptr) {}

	/**
	 * Read and resolve an XTCE document, in place of any this held.
	 *
	 * @param name	The document's name, as its file's path; a status's
	 *		document points to this object's copy of it, which
	 *		lasts until the next parse() or the object goes
	 * @param text	The document's text
	 * @return	As eb_xtce_parse() returns
	 */
	eb_status parse(const std::string &name, const std::string &text)
	{
		return parse(name, text, "", "");
	}

	/**
	 * Read and resolve an XTCE document, in place of any this held,
	 * reading what XTCE leaves open as tcs-xtce's --resolve-open and
	 * --match-implementation options say, as eb_xtce_parse_with() does.
	 *
	 * @param name			The document's name, as for parse()
	 * @param text			The document's text
	 * @param resolve_open		A comma-separated list of
	 *				issue:reading, or "" for none
	 * @param match_implementation	A comma-separated list of
	 *				departure:implementation, or "" for
	 *				none
	 * @return			As eb_xtce_parse_with() returns
	 */
	eb_status parse(const std::string &name, const std::string &text,
		const std::string &resolve_open,
		const std::string &match_implementation = "")
	{
		eb_xtce *xtce = nullptr;
		name_ = name;
		eb_status status = eb_xtce_parse_with(name_.c_str(),
			text.data(), text.size(),
			resolve_open.empty() ? nullptr : resolve_open.c_str(),
			match_implementation.empty() ?
				nullptr : match_implementation.c_str(),
			&xtce);
		if (status.code == EB_OK) {
			eb_xtce_free(xtce_);
			xtce_ = xtce;
		}
		return status;
	}

	/**
	 * Take another document.
	 *
	 * @param other	The document, which is left empty
	 */
	Xtce(Xtce &&other) noexcept
		: name_(std::move(other.name_)), xtce_(other.xtce_)
	{
		other.xtce_ = nullptr;
	}

	Xtce(const Xtce &) = delete;
	Xtce &operator=(const Xtce &) = delete;

	/**
	 * Free the document.
	 */
	~Xtce() { eb_xtce_free(xtce_); }

	/**
	 * Give the document as C sees it.
	 *
	 * @return	The document, or NULL if none has been read
	 */
	const eb_xtce *c() const { return xtce_; }

private:
	/** The document's name, which statuses point to */
	std::string name_;
	/** The document, owned, or NULL */
	eb_xtce *xtce_;
};

/** An argument a function is given. */
struct Arg {
	/** What it is: an eb_value_kind, EB_VALUE_WORD for a word */
	int kind;
	/** Its bytes, for the kinds that have them, and for a word */
	std::string bytes;
	/** Its number, for EB_VALUE_NUMBER */
	double number;
};

/** A function a program gives scripts to call, as call name(...). */
struct Function {
	/** Its name */
	std::string name;
	/** The kind of each argument, an eb_arg_kind */
	std::vector<int> args;
	/** The fewest arguments it takes */
	size_t min_args;
	/** The longest result it gives, or a negative number if unknown */
	int64_t max_len;
	/** Its body, given its arguments and where its result goes; it
	 *  returns 0, or anything else to make the call fail */
	std::function<int(const std::vector<Arg> &, std::string &)> body;
	/** Instead of a body, for a function that gives true or false,
	 *  which a condition can test: given its arguments and where its
	 *  result goes, it returns as a body does */
	std::function<int(const std::vector<Arg> &, bool &)> condition;
};

/** A parsed script, which frees itself. */
class Script {
public:
	/**
	 * Make an empty script, for parse() to parse one into.
	 */
	Script() : functions_(new std::vector<Function>()), script_(nullptr)
	{
	}

	/**
	 * Parse a script, in place of any this held.
	 *
	 * @param text			The script
	 * @param max_match_memory	As for eb_script_parse()
	 * @return			As eb_script_parse() returns
	 */
	eb_status parse(const std::string &text, int64_t max_match_memory = 0)
	{
		return parse(text, {}, max_match_memory);
	}

	/**
	 * Parse a script that starts with variables already set.
	 *
	 * @param text			The script
	 * @param variables		The variables
	 * @param max_match_memory	As for eb_script_parse()
	 * @return			As eb_script_parse_with() returns
	 */
	eb_status parse(const std::string &text,
		const std::vector<Variable> &variables,
		int64_t max_match_memory = 0)
	{
		return parse(text, variables, options(max_match_memory));
	}

	/**
	 * Parse a script, with options, that starts with variables already
	 * set, may call functions the program gives, and may name an XTCE
	 * document's parameters and containers.
	 *
	 * @param text		The script
	 * @param variables	The variables
	 * @param options	How to parse it; its functions and xtce are
	 *			those given here
	 * @param functions	The functions it may call besides the
	 *			built-in ones
	 * @param xtce		The XTCE document, or nullptr for none
	 * @return		As eb_script_parse_with() returns
	 */
	eb_status parse(const std::string &text,
		const std::vector<Variable> &variables,
		const eb_parse_options &options,
		const std::vector<Function> &functions = {},
		const Xtce *xtce = nullptr)
	{
		std::unique_ptr<std::vector<Function>> kept(
			new std::vector<Function>(functions));
		std::vector<eb_variable> list;
		for (const Variable &variable : variables)
			list.push_back(variable.c());
		std::vector<eb_function> table;
		for (const Function &f : *kept)
			table.push_back(eb_function{
				f.name.c_str(), f.args.data(), f.args.size(),
				f.min_args, f.max_len, call,
				const_cast<Function *>(&f),
				static_cast<bool>(f.condition) });
		eb_parse_options given = options;
		given.functions = table.data();
		given.function_count = table.size();
		given.xtce = xtce ? xtce->c() : nullptr;
		eb_script *script = nullptr;
		eb_status status = eb_script_parse_with(text.c_str(), &given,
			list.data(), list.size(), &script);
		if (status.code == EB_OK) {
			eb_script_free(script_);
			script_ = script;
			functions_ = std::move(kept);
		}
		return status;
	}

	/**
	 * Take another script's contents.
	 *
	 * @param other	The script, which is left empty
	 */
	Script(Script &&other) noexcept
		: functions_(std::move(other.functions_)),
		  script_(other.script_)
	{
		other.script_ = nullptr;
	}

	Script(const Script &) = delete;
	Script &operator=(const Script &) = delete;

	/**
	 * Free the script.
	 */
	~Script() { eb_script_free(script_); }

	/**
	 * Give the memory the script's matching needs.
	 *
	 * @return	The number of bytes
	 */
	uint64_t match_memory() const
	{
		return eb_script_match_memory(script_);
	}

	/**
	 * Give the warnings parsing the script gave.
	 *
	 * @return	The warnings, one to a line, or an empty string
	 */
	std::string warnings() const
	{
		return eb_script_warnings(script_);
	}

	/**
	 * Check, without running the script, that under the options'
	 * mem_alloc its commands would allocate nothing while it runs.
	 *
	 * @param options	The settings it would run with
	 * @return		As eb_script_check() returns
	 */
	eb_status check(const Options &options = Options()) const
	{
		return eb_script_check(script_, &options);
	}

	/**
	 * Run the script on an I/O object.
	 *
	 * @param io		The I/O type and its attributes
	 * @param args		The I/O object's arguments
	 * @param options	The settings
	 * @return		As eb_run() returns: EB_OK if the script
	 *			succeeded, EB_FAILURE if it ran
	 *			"exit failure", or the error
	 */
	eb_status run(const std::string &io,
		const std::vector<std::string> &args,
		const Options &options = Options()) const
	{
		std::vector<const char *> argv;
		for (const std::string &arg : args)
			argv.push_back(arg.c_str());
		return eb_run(script_, io.c_str(), argv.data(), argv.size(),
			      &options);
	}

private:
	/**
	 * Make parse options with a limit on the matcher's memory.
	 *
	 * @param max_match_memory	As for eb_script_parse()
	 * @return			The options
	 */
	static eb_parse_options options(int64_t max_match_memory)
	{
		eb_parse_options options;
		eb_parse_options_init(&options);
		options.max_match_memory = max_match_memory;
		return options;
	}

	/**
	 * Call a function's body, as its eb_function_body.
	 *
	 * @param data		The Function
	 * @param args		Its arguments
	 * @param nargs		The number of arguments
	 * @param result	Where its result goes
	 * @return		0 if it succeeded
	 */
	static int call(void *data, const eb_value *args, size_t nargs,
			eb_result *result)
	{
		const Function *f = static_cast<const Function *>(data);
		std::vector<Arg> list;
		for (size_t i = 0; i < nargs; i++) {
			const char *bytes =
				static_cast<const char *>(args[i].bytes);
			std::string held = bytes ?
				std::string(bytes, args[i].len) :
				std::string();
			list.push_back(Arg{ args[i].kind, held,
					    args[i].number });
		}
		if (f->condition) {
			bool truth = false;
			int failed = f->condition(list, truth);
			if (failed)
				return failed;
			return eb_result_bool(result, truth).code;
		}
		std::string out;
		int failed = f->body(list, out);
		if (failed)
			return failed;
		return eb_result_write(result, out.data(), out.size()).code;
	}

	/** The functions the script may call, kept where they don't move,
	 *  as the C library holds pointers to them */
	std::unique_ptr<std::vector<Function>> functions_;

	/** The script, owned, or NULL */
	eb_script *script_;
};

} // namespace expectb
#endif

#endif /* EXPECTB_H */
