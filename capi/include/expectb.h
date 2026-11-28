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
 * This one header serves both languages. Its declarations are C11, which
 * also compiles as C++; for C++, the classes at the end, in the namespace
 * expectb, wrap them, freeing what they own and throwing expectb::Error.
 */

#ifndef EXPECTB_H
#define EXPECTB_H

#include <stddef.h>
#include <stdbool.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/** The script succeeded. */
#define EB_OK		0
/** The script ran "exit failure". */
#define EB_FAILURE	1
/** Something went wrong; eb_error() says what. */
#define EB_ERROR	(-1)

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
	/** When memory may be allocated: EB_MEM_ALLOC_ANY, or
	 *  EB_MEM_ALLOC_PARSING_ONLY, as --mem-alloc=parsing-only, under
	 *  which a script whose commands or I/O object would allocate while
	 *  it runs is refused; the run itself isn't checked */
	int mem_alloc;
	/** The most an expect or match keeps of what came, unless it gives
	 *  its own max, or a negative number for no limit, as --match-max */
	int64_t match_max;
	/** The longest line expect_tty and expect_tty_secret take, unless
	 *  they give their own max, or a negative number for no limit, as
	 *  --expect-tty-max */
	int64_t expect_tty_max;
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

/** A parsed script, ready to run any number of times. */
typedef struct eb_script eb_script;

/** What to do when a script binds a name in a block inside one where it
 *  is already bound, as a variable given to it is, overriding it there. */
typedef enum eb_overrides {
	/** Allow it without a word */
	EB_OVERRIDES_ALLOW = 0,
	/** Allow it, with a warning, which eb_script_warnings() gives */
	EB_OVERRIDES_WARN = 1,
	/** Make it an error, so the script doesn't parse */
	EB_OVERRIDES_ERROR = 2,
} eb_overrides;

/** How to parse a script. eb_parse_options_init() sets the defaults. */
typedef struct eb_parse_options {
	/** The most memory, in bytes, its expect and match commands may
	 *  use: 0 for expectb's default of 64K, or a negative number for
	 *  no limit */
	int64_t max_match_memory;
	/** What to do when a name overrides another, an eb_overrides */
	int overrides;
} eb_parse_options;

/**
 * Set options to their defaults, which are expectb's, and expect(1)'s: the
 * I/O object's read size, a ten-second timeout, no limit on reads,
 * log_user on, no trace or interactive session, and memory allocated at
 * any time.
 *
 * @param options	The options to set
 */
void eb_options_init(eb_options *options);

/**
 * Set parse options to their defaults: expectb's limit on the matcher's
 * memory, and overriding allowed.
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
 * @return			The script, to be freed with
 *				eb_script_free(), or NULL on an error, which
 *				eb_error() gives
 */
eb_script *eb_script_parse(const char *text, int64_t max_match_memory);

/**
 * Parse a script, with options, that starts with variables already set,
 * as if it began by setting them. A program gives a script what it needs
 * to know, such as a host to log in to, this way. The variables are in a
 * block around the script's own, so a script that sets one overrides it.
 *
 * @param text		The script
 * @param options	How to parse it, or NULL for the defaults
 * @param variables	The variables, or NULL if count is 0
 * @param count		The number of variables
 * @return		As for eb_script_parse()
 */
eb_script *eb_script_parse_with(const char *text,
				const eb_parse_options *options,
				const eb_variable *variables, size_t count);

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
 *			"exit failure", or EB_ERROR if the I/O object
 *			couldn't be opened or a command failed, which
 *			eb_error() then says
 */
int eb_run(const eb_script *script, const char *io,
	   const char *const *args, size_t nargs, const eb_options *options);

/**
 * Give the message of the latest error on the calling thread.
 *
 * @return	The message, valid until the next call on this thread that
 *		fails, or an empty string if there has been no error
 */
const char *eb_error(void);

#ifdef __cplusplus
}

#include <stdexcept>
#include <string>
#include <vector>

/** The C++ interface: classes over the C functions above. */
namespace expectb {

/** An error from libexpectb, with its message. */
class Error : public std::runtime_error {
public:
	/**
	 * Make an error from the message of the latest one.
	 */
	Error() : std::runtime_error(eb_error()) {}
};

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

/** A parsed script, which frees itself. */
class Script {
public:
	/**
	 * Parse a script.
	 *
	 * @param text			The script
	 * @param max_match_memory	As for eb_script_parse()
	 */
	explicit Script(const std::string &text, int64_t max_match_memory = 0)
		: Script(text, {}, max_match_memory)
	{
	}

	/**
	 * Parse a script that starts with variables already set.
	 *
	 * @param text			The script
	 * @param variables		The variables
	 * @param max_match_memory	As for eb_script_parse()
	 */
	Script(const std::string &text,
	       const std::vector<Variable> &variables,
	       int64_t max_match_memory = 0)
		: Script(text, variables, options(max_match_memory))
	{
	}

	/**
	 * Parse a script, with options, that starts with variables
	 * already set.
	 *
	 * @param text		The script
	 * @param variables	The variables
	 * @param options	How to parse it
	 */
	Script(const std::string &text,
	       const std::vector<Variable> &variables,
	       const eb_parse_options &options)
		: script_(parse(text, variables, options))
	{
		if (!script_)
			throw Error();
	}

	/**
	 * Take another script's contents.
	 *
	 * @param other	The script, which is left empty
	 */
	Script(Script &&other) noexcept : script_(other.script_)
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
	 * Run the script on an I/O object.
	 *
	 * @param io		The I/O type and its attributes
	 * @param args		The I/O object's arguments
	 * @param options	The settings
	 * @return		True if the script succeeded, false if it ran
	 *			"exit failure"
	 */
	bool run(const std::string &io, const std::vector<std::string> &args,
		 const Options &options = Options()) const
	{
		std::vector<const char *> argv;
		for (const std::string &arg : args)
			argv.push_back(arg.c_str());
		int status = eb_run(script_, io.c_str(), argv.data(),
				    argv.size(), &options);
		if (status == EB_ERROR)
			throw Error();
		return status == EB_OK;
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
	 * Parse a script with options and variables.
	 *
	 * @param text		The script
	 * @param variables	The variables
	 * @param options	How to parse it
	 * @return		As eb_script_parse_with() returns
	 */
	static eb_script *parse(const std::string &text,
				const std::vector<Variable> &variables,
				const eb_parse_options &options)
	{
		std::vector<eb_variable> list;
		for (const Variable &variable : variables)
			list.push_back(variable.c());
		return eb_script_parse_with(text.c_str(), &options,
					    list.data(), list.size());
	}

	/** The script, owned */
	eb_script *script_;
};

} // namespace expectb
#endif

#endif /* EXPECTB_H */
