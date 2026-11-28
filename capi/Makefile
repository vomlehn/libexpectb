# Build libexpectb's C and C++ interface, libexpectb.so and libexpectb.a,
# and test it from C and from C++, with the one header, include/expectb.h.

TARGET = ../../target/debug
CFLAGS = -std=c11 -Wall -Wextra -Werror -Iinclude
CXXFLAGS = -std=c++11 -Wall -Wextra -Werror -Iinclude
LDFLAGS = -L$(TARGET) -Wl,-rpath,$(abspath $(TARGET)) -lexpectb
TESTS = $(TARGET)/test_c $(TARGET)/test_cpp

.PHONY: all
all: test

.PHONY: lib
lib:
	cargo build --target-dir ../../target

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
