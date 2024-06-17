all:
	cargo test -- --nocapture --test-threads=1

.PHONY: doc
doc:
	cd doc && make

.PHONY: clean
clean: doc-clean
	cargo clean

.PHONY: doc-clean
doc-clean:
	cd doc && make clean
