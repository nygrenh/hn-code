# The hn-code packages. Server and clients build separately, each over its own cached
# dependency graph, so neither compiles the other's (Monty and ty, or iced).
{
  lib,
  stdenv,
  runCommand,
  makeBinaryWrapper,
  patchelf,
  craneLib,
  cargoVendorDir,
  src,
  guiRuntimeLibraries,
}:
let
  version = (lib.importTOML (src + "/Cargo.toml")).workspace.package.version;

  build =
    {
      pname,
      description,
      crates,
    }:
    let
      args = {
        inherit
          pname
          version
          src
          cargoVendorDir
          ;
        strictDeps = true;
        cargoExtraArgs = "--locked " + lib.concatMapStringsSep " " (crate: "-p ${crate}") crates;
        # SQLx query macros read the checked-in metadata.
        SQLX_OFFLINE = "1";
        # Tests need a home, git and loopback listeners; scripts/verify.sh runs them.
        doCheck = false;
        meta = {
          inherit description;
          license = lib.licenses.asl20;
          platforms = lib.platforms.unix;
        };
      };
      # Only the shipped binaries' graph; `--all-targets` would add the dev-dependencies.
      cargoArtifacts = craneLib.buildDepsOnly (args // { cargoCheckExtraArgs = ""; });
    in
    craneLib.buildPackage (args // { inherit cargoArtifacts; });

  clients = build {
    pname = "hn-code-clients";
    description = "hn-code clients, unwrapped";
    crates = [
      "hn-code-cli"
      "hn-code-gui"
    ];
  };

  # A client copied out of `clients`, so neither closure holds the other. Its wrapper puts
  # the matching master on PATH, where clients look when it is not beside them.
  client =
    {
      name,
      description,
      fixup ? "",
    }:
    runCommand "${name}-${version}"
      {
        nativeBuildInputs = [
          makeBinaryWrapper
          patchelf
        ];
        meta = clients.meta // {
          inherit description;
          mainProgram = name;
        };
      }
      ''
        install -Dm755 ${clients}/bin/${name} "$out/libexec/${name}"
        ${fixup}
        makeWrapper "$out/libexec/${name}" "$out/bin/${name}" --prefix PATH : ${hn-code-master}/bin
      '';

  # The master looks for its script helper beside its own executable: one derivation, one bin.
  hn-code-master =
    (build {
      pname = "hn-code-master";
      description = "hn-code master and its script helper";
      crates = [
        "hn-code-master"
        "hn-code-script-host"
      ];
    }).overrideAttrs
      (old: {
        meta = old.meta // {
          mainProgram = "hn-code-master";
        };
      });
in
{
  inherit hn-code-master;

  hn-code-cli = client {
    name = "hn-code";
    description = "hn-code command-line client";
  };

  hn-code-gui = client {
    name = "hn-code-gui";
    description = "hn-code desktop client";
    # The GUI opens these with dlopen. RUNPATH, unlike LD_LIBRARY_PATH, does not reach the
    # master it starts or that master's commands.
    fixup = lib.optionalString stdenv.hostPlatform.isLinux ''
      patchelf --add-rpath ${lib.makeLibraryPath guiRuntimeLibraries} "$out/libexec/hn-code-gui"
    '';
  };
}
