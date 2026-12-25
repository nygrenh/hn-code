{
  description = "Rust development environment with hk";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";

    flake-parts.url = "github:hercules-ci/flake-parts";

    crane.url = "github:ipetkov/crane";

    # Only evaluates the Home Manager module in `nix flake check`.
    home-manager = {
      url = "github:nix-community/home-manager";
      inputs.nixpkgs.follows = "nixpkgs";
    };

    rust-overlay = {
      url = "github:oxalica/rust-overlay";
      inputs.nixpkgs.follows = "nixpkgs";
    };

    hk-nix = {
      url = "github:nix-tools/hk-nix";
      inputs.nixpkgs.follows = "nixpkgs";
      inputs.flake-parts.follows = "flake-parts";
    };
  };

  outputs =
    inputs@{
      self,
      flake-parts,
      ...
    }:
    flake-parts.lib.mkFlake { inherit inputs; } {
      systems = [
        "x86_64-linux"
        "aarch64-linux"
        "x86_64-darwin"
        "aarch64-darwin"
      ];

      imports = [
        inputs.hk-nix.flakeModules.default
      ];

      flake.homeModules.default = import ./nix/home-manager.nix (system: self.packages.${system});

      perSystem =
        {
          config,
          system,
          ...
        }:
        let
          pkgs = import inputs.nixpkgs {
            inherit system;

            overlays = [
              inputs.rust-overlay.overlays.default
            ];
          };

          inherit (pkgs) lib;

          hk = config.hk-nix.builtins;

          rustToolchain = pkgs.rust-bin.fromRustupToolchainFile ./rust-toolchain.toml;

          # hk-nix gives builtin steps an isolated PATH containing only the
          # overridden package. Include the native compiler used by Cargo's
          # default linker in the Clippy step's package.
          cargoClippyPackage = pkgs.buildEnv {
            name = "hn-code-cargo-clippy";
            paths = [
              rustToolchain
              pkgs.stdenv.cc
            ];
          };

          craneLib = (inputs.crane.mkLib pkgs).overrideToolchain rustToolchain;

          # Only what Cargo reads, so other edits do not rebuild the packages.
          cargoSource = lib.fileset.toSource {
            root = ./.;
            fileset = lib.fileset.unions [
              ./.cargo/config.toml
              ./Cargo.lock
              ./Cargo.toml
              ./crates
            ];
          };

          # Check derivations have no network and no Cargo registry. Crane vendors from the
          # checksums and git revisions in Cargo.lock, so there is no hash to maintain here.
          cargoVendorDir = craneLib.vendorCargoDeps {
            src = cargoSource;

            # libsqlite3-sys's build script copies bindings with std::fs::copy, which
            # keeps the store's read-only mode, so a rerun can't overwrite its own
            # output. Patch it to replace the file with a writable one.
            overrideVendorCargoPackage =
              package: vendored:
              if package.name != "libsqlite3-sys" then
                vendored
              else
                vendored.overrideAttrs (old: {
                  postPatch = (old.postPatch or "") + ''
                    substituteInPlace build.rs --replace-fail \
                      'std::fs::copy(from, out_path).expect("Could not copy bindings to output directory");' \
                      'let out_path = out_path.as_ref(); let _ = std::fs::remove_file(out_path); std::fs::write(out_path, std::fs::read(from).expect("Could not read bindings")).expect("Could not copy bindings to output directory");'
                  '';
                });
          };

          # callPackage adds override helpers beside the derivations.
          callPackages = path: args: lib.filterAttrs (_: lib.isDerivation) (pkgs.callPackage path args);

          hnCodePackages = callPackages ./nix/package.nix {
            inherit craneLib cargoVendorDir guiRuntimeLibraries;
            src = cargoSource;
          };

          # The manual hn-code convention checker uses a Nix-provided Python environment so
          # hk-nix and CI never need to install Python packages at hook time.
          conventionPython = pkgs.python3.withPackages (pythonPackages: [
            pythonPackages.mypy
            pythonPackages.tree-sitter
            pythonPackages.tree-sitter-rust
          ]);

          # Language-specific formatters. Oxfmt's glob excludes TOML, which Taplo owns.
          formatterSteps = {
            "cargo-fmt" = {
              builtin = hk.cargo_fmt.override {
                package = rustToolchain;
              };

              # Cargo reads Cargo.toml while formatting Rust, so Taplo must run first.
              depends = [ "taplo-format" ];
            };

            "nix-fmt".builtin = hk.nix_fmt.override {
              package = pkgs.nixfmt;
            };

            "taplo-format".builtin = hk.taplo_format.override {
              package = pkgs.taplo;
            };

            shfmt.builtin = hk.shfmt.override {
              package = pkgs.shfmt;
            };

            oxfmt = {
              builtin = hk.oxfmt.override {
                package = pkgs.oxfmt;
              };

              glob = [
                "**/*.js"
                "**/*.mjs"
                "**/*.cjs"
                "**/*.jsx"
                "**/*.ts"
                "**/*.mts"
                "**/*.cts"
                "**/*.tsx"

                "**/*.json"
                "**/*.jsonc"
                "**/*.json5"

                "**/*.yaml"
                "**/*.yml"

                "**/*.md"
                "**/*.markdown"
                "**/*.mdx"

                "**/*.html"
                "**/*.htm"

                "**/*.css"
                "**/*.scss"
                "**/*.less"

                "**/*.graphql"
                "**/*.gql"

                "**/*.vue"

                "**/*.handlebars"
                "**/*.hbs"
              ];
            };
          };

          # Fast Rust-native text cleanup built into hk; may overlap formatters, but hk coordinates file access.
          textCleanupSteps = {
            "byte-order-marker".builtin = hk.byte_order_marker;

            "mixed-line-ending".builtin = hk.mixed_line_ending;

            newlines.builtin = hk.newlines;

            "trailing-whitespace".builtin = hk.trailing_whitespace;
          };

          # Fast safety checks suitable for every commit.
          safetySteps = {
            "check-added-large-files".builtin = hk.check_added_large_files;

            "check-case-conflict".builtin = hk.check_case_conflict;

            "check-executables-have-shebangs".builtin = hk.check_executables_have_shebangs;

            "check-merge-conflict".builtin = hk.check_merge_conflict;

            "check-symlinks".builtin = hk.check_symlinks;

            "detect-private-key".builtin = hk.detect_private_key;
          };

          # Expensive validation via `hk check --all` or `nix flake check`; not a Git hook.
          qualitySteps = {
            "cargo-clippy".builtin = hk.cargo_clippy.override {
              package = cargoClippyPackage;
            };
            "cargo-clippy".env.CC = "cc";
            "cargo-clippy".env.CARGO_HOME = "${cargoVendorDir}";
            "cargo-clippy".env.CARGO_NET_OFFLINE = "true";
            # Keep Nix-vendored build outputs out of Cargo's ordinary target.
            "cargo-clippy".env.CARGO_TARGET_DIR = "target/hk-clippy";
            "cargo-clippy".env.SQLX_OFFLINE = "1";

            deadnix.builtin = hk.deadnix.override {
              package = pkgs.deadnix;
            };

            taplo.builtin = hk.taplo.override {
              package = pkgs.taplo;
            };

            shellcheck.builtin = hk.shellcheck.override {
              package = pkgs.shellcheck;
            };

            actionlint.builtin = hk.actionlint.override {
              package = pkgs.actionlint;
            };
          };

          hnCodeConventionFix = {
            fix = "${conventionPython}/bin/python3 ${./scripts}/check_conventions.py --fix {{files}}";
          };

          hnCodeConventionCheck = {
            check = "${conventionPython}/bin/python3 ${./scripts}/check_conventions.py {{files}}";
          };

          preCommitSteps =
            formatterSteps
            // textCleanupSteps
            // safetySteps
            // {
              "hn-code-conventions" = hnCodeConventionFix // hnCodeConventionCheck;
            };

          comprehensiveSteps = preCommitSteps // qualitySteps;

          corePackages = [
            # Rust compiler, Cargo, rustfmt, rust-analyzer, Clippy, sources, llvm-tools.
            rustToolchain

            # Native build dependencies.
            pkgs.clang
            # Cargo invokes the platform's conventional `cc` linker name.
            pkgs.stdenv.cc
            pkgs.cmake
            pkgs.openssl
            pkgs.pkg-config

            # Hook runner with the generated hk configuration.
            config.hk-nix.wrappedPackage

            # Common development tools.
            pkgs.bacon
            pkgs.cargo-edit
            pkgs.cargo-deny
            pkgs.cargo-insta
            pkgs.cargo-fuzz
            pkgs.cargo-nextest
            # SQLx CLI with nixpkgs' SQLite support for offline metadata.
            pkgs.sqlx-cli
            pkgs.cargo-watch
            pkgs.git
            pkgs.just
            pkgs.nil
            pkgs.sccache
            pkgs.watchexec

            # Python and Tree-sitter for the manual `hn-code-conventions` hk group.
            conventionPython

            # Formatters for editors and direct invocation.
            pkgs.nixfmt
            pkgs.oxfmt
            pkgs.shfmt
            pkgs.taplo
          ];

          fullPackages =
            corePackages
            ++ [
              # Additional Rust analysis and maintenance tools.
              pkgs.cargo-audit
              pkgs.cargo-expand
              pkgs.cargo-llvm-cov
              pkgs.cargo-outdated

              # Tools also used by comprehensive hk checks.
              pkgs.actionlint
              pkgs.deadnix
              pkgs.shellcheck
              pkgs.typos
            ]
            ++ lib.optionals pkgs.stdenv.isLinux [
              pkgs.gdb
              pkgs.lldb
            ];

          # C cross compiler for the x86_64-pc-windows-gnu target.
          mingwCc = pkgs.pkgsCross.mingwW64.stdenv.cc;

          # Runtime-only: kept off PATH and out of checks and build inputs.
          guiRuntimeLibraries = lib.optionals pkgs.stdenv.isLinux [
            pkgs.wayland
            pkgs.libxkbcommon
            pkgs.libx11
            pkgs.libxcursor
            pkgs.libxi
            pkgs.libxrandr
            pkgs.vulkan-loader
            pkgs.libGL
          ];

          mkDevShell =
            packages:
            pkgs.mkShell {
              inherit packages;

              RUST_SRC_PATH = "${rustToolchain}/lib/rustlib/src/rust/library";

              RUSTC_WRAPPER = lib.getExe pkgs.sccache;

              # SQLx compile-time query macros use checked-in metadata.
              SQLX_OFFLINE = "1";

              # hn-code-gui loads windowing and graphics libraries at runtime (dlopen).
              LD_LIBRARY_PATH = lib.optionalString pkgs.stdenv.isLinux (lib.makeLibraryPath guiRuntimeLibraries);

              # Regenerate hk config, then repair/install the local Git hooks if
              # missing or stale. hk 1.51 emits a bypass guard, so the tracked
              # adapter restores unconditional commands after hk-nix runs.
              shellHook = ''
                ${config.hk-nix.shellHook}

                # Keep ordinary Cargo builds in a worktree-local writable
                # target, separate from hk's Nix-vendored Clippy target.
                if [ -e .git ]; then
                  hn_code_repo_root="$(git rev-parse --show-toplevel)"
                  export CARGO_TARGET_DIR="''${hn_code_repo_root}/.local/cargo-target"
                  unset hn_code_repo_root
                fi

                if [ -e .git ] && ! ${./scripts/check-hk-hooks.sh}; then
                  echo "hk-nix: Git hooks missing or stale, installing repository hooks" >&2
                  ${./scripts/install-hk-hooks.sh}
                fi
              '';
            };

          # Installable package so the devcontainer can put these on PATH outside
          # the dev shell, which direnv can't reach.
          mkToolEnv =
            name: packages:
            pkgs.buildEnv {
              inherit name;

              paths = packages;
            };
        in
        {
          # Share this pkgs (with rust-overlay) with hk-nix and other modules.
          _module.args.pkgs = pkgs;

          # nix flake check runs the comprehensive read-only hook.
          hk-nix.checkHook = "check";

          hk-nix.settings = {
            fail_fast = true;

            # fuzz/ is a standalone nightly-only cargo-fuzz workspace (see
            # Cargo.toml's `exclude`); hk's stable Nix-vendored toolchain
            # cannot lint or format it.
            exclude = [ "fuzz/**" ];

            hooks = {
              # Fix and re-stage only committed content; no pre-push hook, run
              # `hk check --all` manually for comprehensive validation.
              "pre-commit" = {
                fix = true;
                stash = "git";
                steps = preCommitSteps;
              };

              # Keep post-commit fast: remind developers to run the complete
              # read-only verification workflow manually when a task is finished.
              "post-commit" = {
                fix = false;
                stash = "none";
                steps = {
                  reminder = {
                    check = ''
                      printf '%s\n' \
                        'Task complete? Run: nix develop --command ./scripts/verify.sh' \
                        'It is read-only; remaining findings need manual fixes.'
                    '';
                  };
                };
              };

              # Comprehensive read-only validation for `nix flake check` / `hk check`; not a Git hook.
              check = {
                steps = comprehensiveSteps;
              };

              # Whole-project formatting used by hk fix.
              fix = {
                fix = true;
                stash = "none";
                steps =
                  formatterSteps
                  // textCleanupSteps
                  // {
                    "hn-code-conventions" = hnCodeConventionFix;
                  };
              };

              # Manual-only structural checks. Run with:
              # `hk run hn-code-conventions --all --check`.
              "hn-code-conventions" = {
                fix = false;
                stash = "none";
                steps = {
                  "check-conventions" = hnCodeConventionCheck;

                  "test-conventions" = {
                    check = "cd {{root}} && PYTHONDONTWRITEBYTECODE=1 ${conventionPython}/bin/python3 -m unittest scripts.test_check_conventions";
                  };

                  "check-conventions-types" = {
                    check = "cd {{root}} && MYPYPATH={{root}}/scripts ${conventionPython}/bin/mypy --strict scripts/check_conventions.py scripts/test_check_conventions.py && MYPYPATH={{root}}/scripts ${conventionPython}/bin/mypy --strict scripts/gui_conventions.py && ${conventionPython}/bin/mypy --strict -p scripts.eval -m scripts.test_eval";
                  };
                };
              };
            };
          };

          devShells = {
            default = mkDevShell corePackages;

            full = mkDevShell fullPackages;

            # `nix develop .#fuzz --command cargo fuzz build --fuzz-dir fuzz`;
            # nightly pinned by flake.lock, no sccache wrapper.
            fuzz = pkgs.mkShell {
              packages = [
                (pkgs.rust-bin.selectLatestNightlyWith (toolchain: toolchain.minimal))
                pkgs.cargo-fuzz
              ];
            };

            # Model evaluation, docs/evaluation.md. Runs outside the Nix sandbox, which has no
            # GPU, network or model weights; no hooks, so a run changes nothing in the checkout.
            eval = pkgs.mkShell {
              packages = [
                rustToolchain
                pkgs.git
                pkgs.llama-cpp
                pkgs.python3
              ]
              ++ lib.optional pkgs.stdenv.isLinux pkgs.bubblewrap;
            };
          }
          // lib.optionalAttrs pkgs.stdenv.isLinux {
            # `nix develop .#windows --command scripts/check_windows.sh` cross-checks
            # the Windows build; C code in build scripts needs the mingw compiler.
            # Absolute paths, not `packages`: the cross wrapper's setup hook would
            # point the host CC and AR at mingw.
            windows = (mkDevShell corePackages).overrideAttrs (old: {
              CC_x86_64_pc_windows_gnu = "${mingwCc}/bin/x86_64-w64-mingw32-gcc";
              AR_x86_64_pc_windows_gnu = "${mingwCc.bintools}/bin/x86_64-w64-mingw32-ar";
              CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER = "${mingwCc}/bin/x86_64-w64-mingw32-gcc";
              # Rust's windows-gnu std links libpthread.a.
              CARGO_TARGET_X86_64_PC_WINDOWS_GNU_RUSTFLAGS = "-L native=${pkgs.pkgsCross.mingwW64.windows.pthreads}/lib";
              # Only target-prefixed tools; rustc calls dlltool when linking tests.
              shellHook = old.shellHook + ''
                export PATH="${mingwCc.bintools}/bin:$PATH"
              '';
            });
          };

          packages = hnCodePackages // {
            # Every program in one profile entry.
            default = pkgs.symlinkJoin {
              name = "hn-code";
              paths = lib.attrValues hnCodePackages;
              meta.mainProgram = "hn-code";
            };

            dev-tools = mkToolEnv "hn-code-dev-tools" corePackages;

            full-dev-tools = mkToolEnv "hn-code-full-dev-tools" fullPackages;
          };

          checks =
            callPackages ./nix/checks.nix {
              inherit craneLib cargoVendorDir rustToolchain;
              src = ./.;
              packages = hnCodePackages;
              allPackages = config.packages.default;
            }
            // lib.optionalAttrs pkgs.stdenv.isLinux {
              home-manager = pkgs.callPackage ./nix/home-manager-check.nix {
                inherit (inputs) home-manager;
                inherit (hnCodePackages) hn-code-master;
                module = self.homeModules.default;
              };
            };
        };
    };
}
