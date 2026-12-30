.PHONY: lint format dev-setup dev-install prod-install test install-test-requirements benchmarks

# Commands
## Python
ruff	= ruff check python/ examples/
format	= ruff format python/ examples/
mypy	= mypy python/
pytest	= pytest -v
## Rust
clippy		= cargo clippy --no-default-features --features tests,writer --all-targets
fmt		= cargo fmt
cargo-test	= cargo test --no-default-features --features tests,writer
## Docs
pdoc	= pdoc -o docs python/fastexcel_rw

lint-python:
	$(ruff)
	$(format)  --check --diff
	$(mypy)

lint-rust:
	$(clippy)

lint: lint-rust lint-python

format-python:
	$(ruff) --fix
	$(format)

format-rust:
	$(fmt)
	$(clippy) --fix --lib -p fastexcel_rw --allow-dirty --allow-staged

format: format-rust format-python

install-build-requirements:
	pip install -U -r build-requirements.txt

install-test-requirements: install-build-requirements
	uv pip install -U -r test-requirements.txt

install-doc-requirements: install-build-requirements
	uv pip install -r doc-requirements.txt

dev-setup: install-test-requirements install-doc-requirements
	pre-commit install

dev-install:
	maturin develop --uv -E pandas,polars -F writer

prod-install:
	./prod_install.sh

test-rust:
	$(cargo-test)

test-python:
	$(pytest)

test: test-rust test-python

doc:
	$(pdoc)

test-ci: dev-install test

benchmarks: prod-install
	pytest ./python/tests/benchmarks/speed.py
