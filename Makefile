.PHONY: all build fast check watch matrix boards test verify clippy pkg abi size bloat lint fmt flash info clean distclean doctor ports dock mount wire provision media help

all: build

build:
	@./farad build

fast:
	@./farad build --fast

check:
	@./farad check

watch:
	@./farad watch

matrix:
	@./farad build --target all

boards:
	@./farad boards

test:
	@./farad test

verify:
	@./farad verify

clippy:
	@./farad clippy

pkg:
	@./farad pkg

abi:
	@./farad abi --check

size:
	@./farad size

map:
	@./farad map overview

bloat:
	@./farad bloat audit

lint:
	@./farad lint report

fmt:
	@./farad fmt

flash:
	@./farad flash

info:
	@./farad info

doctor:
	@./farad doctor

ports:
	@./farad ports

dock:
	@./farad dock

mount:
	@./farad mount

wire:
	@./farad wire

provision:
	@./farad provision

media:
	@./farad media all

clean:
	@./farad clean

distclean:
	@./farad distclean

help:
	@./farad help
