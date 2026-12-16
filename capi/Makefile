# Build libexpectb's C and C++ interface, libexpectb.so and libexpectb.a,
# and test it from C and from C++, with the one header, include/expectb.h.
# "make install" installs the release build, the header, a pkg-config file
# and libexpectb(3), as the .deb and .rpm packages carry them.

TARGET = ../../target/debug
CFLAGS = -std=c11 -Wall -Wextra -Werror -Iinclude
# Built without exceptions, as the C++ interface throws none: a throw in
# the header would fail to build
CXXFLAGS = -std=c++11 -fno-exceptions -Wall -Wextra -Werror -Iinclude
LDFLAGS = -L$(TARGET) -Wl,-rpath,$(abspath $(TARGET)) -lexpectb
TESTS = $(TARGET)/test_c $(TARGET)/test_cpp

# Where "make install" puts things: under DESTDIR, when staging a package
DESTDIR ?=
PREFIX ?= /usr/local
LIBDIR ?= $(PREFIX)/lib
INCLUDEDIR ?= $(PREFIX)/include
MANDIR ?= $(PREFIX)/share/man

RELEASE = ../../target/release
VERSION := $(shell sed -n 's/^version *= *"\(.*\)"/\1/p' Cargo.toml | head -1)
MAJOR := $(word 1,$(subst ., ,$(VERSION)))
MINOR := $(word 2,$(subst ., ,$(VERSION)))
# The release series the soname names, as build.rs gives it: before 1.0,
# when a minor release may break what came before, major.minor
SERIES := $(if $(filter 0,$(MAJOR)),$(MAJOR).$(MINOR),$(MAJOR))
# What a program linked with libexpectb.a needs besides, as rustc's
# --print native-static-libs gives it
PRIVATE = -lgcc_s -lutil -lrt -lpthread -lm -ldl -lc

.PHONY: all
all: test

# With the soname's link, which programs linked with it look for
.PHONY: lib
lib:
	cargo build --target-dir ../../target
	ln -sf libexpectb.so $(TARGET)/libexpectb.so.$(SERIES)

$(TARGET)/test_c: tests/test_c.c include/expectb.h lib
	$(CC) $(CFLAGS) -o $@ tests/test_c.c $(LDFLAGS)

$(TARGET)/test_cpp: tests/test_cpp.cpp include/expectb.h lib
	$(CXX) $(CXXFLAGS) -o $@ tests/test_cpp.cpp $(LDFLAGS)

# The header compiles as C and as C++ on its own, too
.PHONY: test
test: $(TESTS)
	echo '#include <expectb.h>' | $(CC) $(CFLAGS) -fsyntax-only -x c -
	echo '#include <expectb.h>' | $(CXX) $(CXXFLAGS) -fsyntax-only -x c++ -
	$(TARGET)/test_c
	$(TARGET)/test_cpp

# The release build, stripped as packages expect
.PHONY: release
release:
	CARGO_PROFILE_RELEASE_STRIP=true \
		cargo build --release --target-dir ../../target

# The shared library as libexpectb.so.VERSION, with the soname's link
# and the link -lexpectb finds; the static library; the header; the
# pkg-config file; and the man page
.PHONY: install
install: release
	install -d $(DESTDIR)$(LIBDIR)/pkgconfig $(DESTDIR)$(INCLUDEDIR) \
		$(DESTDIR)$(MANDIR)/man3
	install -m 755 $(RELEASE)/libexpectb.so \
		$(DESTDIR)$(LIBDIR)/libexpectb.so.$(VERSION)
	ln -sf libexpectb.so.$(VERSION) \
		$(DESTDIR)$(LIBDIR)/libexpectb.so.$(SERIES)
	ln -sf libexpectb.so.$(SERIES) $(DESTDIR)$(LIBDIR)/libexpectb.so
	install -m 644 $(RELEASE)/libexpectb.a $(DESTDIR)$(LIBDIR)/libexpectb.a
	install -m 644 include/expectb.h $(DESTDIR)$(INCLUDEDIR)/expectb.h
	sed -e 's,@PREFIX@,$(PREFIX),' -e 's,@LIBDIR@,$(LIBDIR),' \
	    -e 's,@INCLUDEDIR@,$(INCLUDEDIR),' -e 's,@VERSION@,$(VERSION),' \
	    -e 's,@PRIVATE@,$(PRIVATE),' \
	    expectb.pc.in >$(DESTDIR)$(LIBDIR)/pkgconfig/expectb.pc
	chmod 644 $(DESTDIR)$(LIBDIR)/pkgconfig/expectb.pc
	gzip -9n <../docs/libexpectb.3 >$(DESTDIR)$(MANDIR)/man3/libexpectb.3.gz
