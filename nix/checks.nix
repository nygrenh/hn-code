# Sandboxed checks over a source copy; scripts/verify.sh stays the authoritative gate.
{
  lib,
  runCommand,
  git,
  python3,
  craneLib,
  cargoVendorDir,
  rustToolchain,
  src,
  packages,
  allPackages,
}:
let
  # Runs `script` in a writable copy of the repository with the vendored crates.
  inRepository =
    name: tools: script:
    runCommand "hn-code-${name}"
      {
        nativeBuildInputs = tools;
        CARGO_HOME = "${cargoVendorDir}";
        CARGO_NET_OFFLINE = "true";
        PYTHONDONTWRITEBYTECODE = "1";
      }
      ''
        cp -R ${src} source
        chmod -R u+w source
        cd source
        ${script}
        touch "$out"
      '';

  # Each crate that checks in encoded bodies or migration snapshots.
  snapshotArgs = {
    pname = "hn-code-snapshots";
    version = "0";
    inherit src cargoVendorDir;
    strictDeps = true;
    CARGO_PROFILE = "dev";
    SQLX_OFFLINE = "1";
    cargoExtraArgs =
      "--locked "
      + lib.concatMapStringsSep " " (crate: "-p ${crate}") [
        "hn-code-event-records"
        "hn-code-protocol"
        "hn-code-client-cache-sqlite"
        "hn-code-master-sqlite"
        "hn-code-session-sqlite"
      ];
  };
in
{
  cargo-offline = inRepository "cargo-offline" [ rustToolchain ] ''
    cargo metadata --locked --offline --format-version 1 >/dev/null
  '';

  crate-graph =
    inRepository "crate-graph"
      [
        rustToolchain
        python3
      ]
      ''
        python3 -m unittest scripts.test_check_crate_graph
        python3 scripts/check_crate_graph.py
      '';

  # The sandbox has no history, so this covers every tracked file, not only the diff. Fuzz
  # seeds are exact protocol bytes.
  diff-check = inRepository "diff-check" [ git ] ''
    git init --quiet .
    git add --all
    git --no-pager diff --cached --check -- . ':!fuzz/seeds'
  '';

  snapshots = craneLib.cargoNextest (
    snapshotArgs
    // {
      cargoArtifacts = craneLib.buildDepsOnly snapshotArgs;
      cargoNextestExtraArgs = "-E 'test(snapshot)'";
    }
  );

  # The helper is beside the master and speaks its protocol: it answers a closed stdin
  # with a framing error, not a loader or start-up failure.
  packaged-binaries = runCommand "hn-code-packaged-binaries" { } ''
    master=$(readlink -f ${lib.getExe packages.hn-code-master})
    helper=$(dirname "$master")/hn-code-script-host
    "$master" --version
    test -x "$helper"
    status=0
    "$helper" </dev/null >stdout 2>stderr || status=$?
    cat stderr
    test "$status" -eq 1
    grep -q '^script host: ' stderr
    export HOME=$PWD
    ${lib.getExe packages.hn-code-cli} --version
    ${lib.getExe packages.hn-code-cli} master status --data-dir "$PWD/data" | grep 'is not running'
    ${lib.getExe packages.hn-code-gui} --help >/dev/null
    touch "$out"
  '';

  # The evaluation harness against a fake model, driving the packaged binaries.
  eval-harness =
    inRepository "eval-harness"
      [
        git
        python3
      ]
      ''
        export HN_CODE_EVAL_BIN=${allPackages}/bin
        # bubblewrap cannot nest in the build sandbox, which already confines the commands.
        export HN_CODE_EVAL_ARGS=--no-sandbox
        python3 -m unittest scripts.test_eval
      '';
}
