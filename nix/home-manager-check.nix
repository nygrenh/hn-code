# Evaluates the Home Manager module and inspects the unit it generates. Starts nothing.
{
  lib,
  pkgs,
  runCommand,
  systemd,
  writeShellScriptBin,
  home-manager,
  module,
  hn-code-master,
}:
let
  # Units are inspected with a stand-in, so this check does not wait for the real build.
  stand-in = writeShellScriptBin "hn-code-master" "exit 1";

  evaluate =
    settings:
    home-manager.lib.homeManagerConfiguration {
      inherit pkgs;
      modules = [
        module
        {
          home = {
            username = "tester";
            homeDirectory = "/home/tester";
            stateVersion = "26.05";
            # The two inputs are locked separately; only this evaluation combines them.
            enableNixpkgsReleaseCheck = false;
          };
          services.hn-code-master = {
            enable = true;
          }
          // settings;
        }
      ];
    };
  unitOf =
    settings:
    (evaluate (settings // { package = stand-in; }))
    .config.xdg.configFile."systemd/user/hn-code-master.service".source;
  # Forces the assertions as well as the option types.
  refused = settings: !(builtins.tryEval (evaluate settings).activationPackage.drvPath).success;

  plain = unitOf { };
  tuned = unitOf {
    dataDir = "/srv/with space/100%";
    listen = "0.0.0.0:9000";
    endpoints = [
      "wss://a.example"
      "wss://b.example"
    ];
    name = ''the "big" one'';
    settings.runtime = {
      actor_shutdown_deadline_s = 100;
      max_open_sessions = 10;
    };
    environmentFiles = [ "/run/secrets/hn-code.env" ];
  };
in
assert lib.assertMsg (
  (evaluate { }).config.services.hn-code-master.package.drvPath == hn-code-master.drvPath
) "the module's default package is not the flake's";
assert lib.assertMsg (!refused { package = stand-in; }) "the plain configuration was refused";
assert lib.assertMsg (refused { dataDir = "relative"; }) "a relative dataDir was accepted";
assert lib.assertMsg (refused { settings.listen = "x"; }) "settings.listen was accepted";
assert lib.assertMsg (refused {
  environmentFiles = [ ./home-manager.nix ];
}) "a secret file in the Nix store was accepted";
assert lib.assertMsg (refused {
  environmentFiles = [ "${./home-manager.nix}" ];
}) "a store path as secret file was accepted";
runCommand "hn-code-home-manager-check" { nativeBuildInputs = [ systemd ]; } ''
  has() { grep -qxF -- "$2" "$1" || { echo "missing from $1: $2" >&2; cat "$1" >&2; exit 1; }; }
  lacks() { if grep -E -- "$2" "$1"; then echo "unexpected in $1: $2" >&2; exit 1; fi; }

  for unit in ${plain} ${tuned}; do
    has "$unit" KillMode=mixed
    has "$unit" UMask=0077
    has "$unit" WantedBy=default.target
    lacks "$unit" '^(DynamicUser|User|Group)='
  done
  has ${plain} TimeoutStopSec=97
  has ${plain} LimitNOFILE=2816
  has ${plain} 'Environment="HN_CODE_DATA_DIR=/home/tester/.local/share/hn-code/master"'
  lacks ${plain} '^EnvironmentFile='
  has ${tuned} TimeoutStopSec=182
  has ${tuned} LimitNOFILE=602
  has ${tuned} 'Environment="HN_CODE_DATA_DIR=/srv/with space/100%%"'
  has ${tuned} 'Environment="HN_CODE_ENDPOINTS=wss://a.example,wss://b.example"'
  has ${tuned} 'Environment="HN_CODE_MASTER_NAME=the \"big\" one"'
  has ${tuned} EnvironmentFile=/run/secrets/hn-code.env

  mkdir -p home runtime units
  cp ${plain} units/hn-code-master.service
  HOME=$PWD/home XDG_RUNTIME_DIR=$PWD/runtime SYSTEMD_UNIT_PATH=$PWD/units: \
    systemd-analyze --user verify --recursive-errors=no units/hn-code-master.service

  # The pre-start step: private directory, linked file, and no overwrite.
  prepare() { sed -n 's/^ExecStartPre=//p' "$1"; }
  export HN_CODE_DATA_DIR=$PWD/state/data
  $(prepare ${tuned})
  test "$(stat -c %a state/data)" = 700
  grep -q 'actor_shutdown_deadline_s = 100' state/data/master.toml
  $(prepare ${tuned})
  $(prepare ${plain})
  test ! -e state/data/master.toml
  echo 'listen = "127.0.0.1:1"' >state/data/master.toml
  if $(prepare ${tuned}) 2>message; then echo "a user's master.toml was replaced" >&2; exit 1; fi
  grep -q 'master.toml exists' message
  $(prepare ${plain})
  grep -q '127.0.0.1:1' state/data/master.toml
  touch "$out"
''
