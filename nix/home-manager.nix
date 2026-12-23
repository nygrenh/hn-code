# `services.hn-code-master`: the master as a systemd user service, running as the user whose
# projects it works on.
packagesFor:
{
  config,
  lib,
  pkgs,
  ...
}:
let
  cfg = config.services.hn-code-master;
  toml = pkgs.formats.toml { };
  configFile = toml.generate "master.toml" cfg.settings;

  # The values in force unless `settings` changes them; keep in step with
  # `RuntimeConfigParts::new` and `EndpointConfigParts::new`.
  runtime = {
    actor_shutdown_deadline_s = 15;
    store_op_deadline_s = 10;
    max_open_sessions = 256;
    nofile_per_session = 9;
    nofile_reserved = 512;
  }
  // (cfg.settings.runtime or { });
  endpoint = {
    drain_deadline_s = 2;
  }
  // (cfg.settings.endpoint or { });

  # The master drains its endpoint, then its actors, then two store operations. The margin
  # covers its own fixed allowances, so systemd never kills it while it still drains.
  stopTimeoutSec =
    endpoint.drain_deadline_s
    + runtime.actor_shutdown_deadline_s
    + 2 * runtime.store_op_deadline_s
    + 60;

  # One quoted `Environment=` assignment; `%` starts a systemd specifier.
  assignment = name: value: lib.replaceStrings [ "%" ] [ "%%" ] (builtins.toJSON "${name}=${value}");

  # Links master.toml into the data directory, which must be private before the master opens
  # it. A file that `hn-code-master` or the user wrote is never replaced.
  prepare = pkgs.writeShellScript "hn-code-master-prepare" ''
    set -eu
    umask 077
    file="$HN_CODE_DATA_DIR/master.toml"
    ${
      if cfg.settings == { } then
        ''
          if [ -L "$file" ]; then rm -- "$file"; fi
        ''
      else
        ''
          mkdir -p -- "$HN_CODE_DATA_DIR"
          if [ -e "$file" ] && [ ! -L "$file" ]; then
            echo "$file exists: move its keys to services.hn-code-master and delete it" >&2
            exit 1
          fi
          ln -sfn -- ${configFile} "$file"
        ''
    }
  '';
in
{
  options.services.hn-code-master = {
    enable = lib.mkEnableOption "the hn-code master as a user service";

    package = lib.mkOption {
      type = lib.types.package;
      default = (packagesFor pkgs.stdenv.hostPlatform.system).hn-code-master;
      defaultText = lib.literalMD "`hn-code-master` of the hn-code flake";
      description = "The package with `hn-code-master` and its script helper in one `bin`.";
    };

    dataDir = lib.mkOption {
      type = lib.types.str;
      default = "${config.xdg.dataHome}/hn-code/master";
      defaultText = lib.literalExpression ''"''${config.xdg.dataHome}/hn-code/master"'';
      description = "Absolute data directory. The default is the one the clients look in.";
    };

    listen = lib.mkOption {
      type = lib.types.str;
      default = "127.0.0.1:4321";
      example = "0.0.0.0:4321";
      description = "The `ip:port` the listener binds.";
    };

    endpoints = lib.mkOption {
      type = lib.types.listOf lib.types.str;
      default = [ ];
      example = [ "wss://master.example.org" ];
      description = "URLs put into invites; empty means the listen address.";
    };

    name = lib.mkOption {
      type = lib.types.nullOr lib.types.str;
      default = null;
      description = "Display name, stored at the first start.";
    };

    settings = lib.mkOption {
      type = toml.type;
      default = { };
      example = {
        runtime.actor_shutdown_deadline_s = 30;
      };
      description = ''
        The `runtime` and `endpoint` tables of `master.toml`. The file goes into the
        world-readable Nix store, and the master has no secret setting.
      '';
    };

    searchPath = lib.mkOption {
      type = lib.types.listOf lib.types.str;
      default = [
        "${config.home.profileDirectory}/bin"
        "/run/wrappers/bin"
        "/run/current-system/sw/bin"
        "/nix/var/nix/profiles/default/bin"
        "/usr/local/bin"
        "/usr/bin"
        "/bin"
      ];
      defaultText = lib.literalMD "the Home Manager profile, then the system's directories";
      description = ''
        `PATH` of the master and so of every command it runs; Git is added at the end. A user
        service does not see the `PATH` of your shell.
      '';
    };

    environmentFiles = lib.mkOption {
      # Refuses store paths and path literals below a flake, which would copy the secret.
      type = lib.types.listOf lib.types.externalPath;
      default = [ ];
      example = [ "/run/user/1000/secrets/hn-code.env" ];
      description = ''
        Files of `NAME=value` lines read when the service starts, for values that must not
        enter the Nix store, such as a proxy URL with a password. Provider API keys do not
        belong here: a client sends them to the master, which keeps them in its key store.
      '';
    };
  };

  config = lib.mkIf cfg.enable {
    assertions = [
      (lib.hm.assertions.assertPlatform "services.hn-code-master" pkgs lib.platforms.linux)
      {
        assertion = lib.hasPrefix "/" cfg.dataDir;
        message = "services.hn-code-master.dataDir must be an absolute path.";
      }
      {
        assertion = lib.all (table: table == "runtime" || table == "endpoint") (lib.attrNames cfg.settings);
        message = "services.hn-code-master.settings holds only `runtime` and `endpoint`; `listen`, `endpoints` and `name` are options.";
      }
    ];

    systemd.user.services.hn-code-master = {
      Unit = {
        Description = "hn-code master";
        StartLimitIntervalSec = 300;
        StartLimitBurst = 5;
      };

      Service = {
        Type = "exec";
        ExecStartPre = "${prepare}";
        ExecStart = "${lib.getExe' cfg.package "hn-code-master"} serve";
        Environment = [
          (assignment "HN_CODE_DATA_DIR" cfg.dataDir)
          (assignment "HN_CODE_LISTEN" cfg.listen)
          (assignment "PATH" (lib.concatStringsSep ":" (cfg.searchPath ++ [ "${lib.getBin pkgs.git}/bin" ])))
        ]
        ++ lib.optional (cfg.endpoints != [ ]) (
          assignment "HN_CODE_ENDPOINTS" (lib.concatStringsSep "," cfg.endpoints)
        )
        ++ lib.optional (cfg.name != null) (assignment "HN_CODE_MASTER_NAME" cfg.name);
        EnvironmentFile = map toString cfg.environmentFiles;
        UMask = "0077";
        LimitNOFILE = runtime.max_open_sessions * runtime.nofile_per_session + runtime.nofile_reserved;

        Restart = "on-failure";
        RestartSec = 5;
        # Bad configuration, or another master holds the data directory.
        RestartPreventExitStatus = "2 3";

        # Only the master gets SIGTERM, so it can stop its commands and record how they ended;
        # whatever is left in the control group when it exits is killed.
        KillMode = "mixed";
        TimeoutStopSec = stopTimeoutSec;
      };

      Install.WantedBy = [ "default.target" ];
    };
  };
}
