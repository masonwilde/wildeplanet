manifest := justfile_directory() / "Cargo.toml"

# List the recipes.
default:
    @just --list

# Write a planet's globe page beside it and open it in the browser, as `just view small.wp 256`.
[no-cd]
view planet cells="512":
    cargo run --release --quiet --manifest-path "{{manifest}}" -p wildeplanet-preview -- "{{planet}}" --out "{{without_extension(planet)}}.html" --cells {{cells}}
    xdg-open "{{without_extension(planet)}}.html"

# Write a test planet into .tmp/planets, as `just test-planet --name small --cells 256`.
test-planet *flags:
    cargo run --release --manifest-path "{{manifest}}" -p wildeplanet-format --example test_planet -- --out "{{justfile_directory()}}/.tmp/planets" {{flags}}

# Run every test.
test:
    cargo test --manifest-path "{{manifest}}" --workspace
