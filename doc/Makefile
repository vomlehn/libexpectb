MANPATH = $(PWD)/man

all: 	$(MANPATH)/man3/libexpectb.3.gz
	MANPATH=$(MANPATH) man libexpectb

$(MANPATH)/man3/libexpectb.3.gz: libexpectb.3
	mkdir -p $(@D) && gzip <$^ >$@
	
clean:
	rm -rf $(MANPATH)/man3
