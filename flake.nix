{
  description = "Subsync Studio, a subtitle synchronization app";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
    rust-overlay = {
      url = "github:oxalica/rust-overlay";
      inputs.nixpkgs.follows = "nixpkgs";
    };
  };

  outputs = { nixpkgs, rust-overlay, ... }:
    let
      system = "x86_64-linux";
      pkgs = import nixpkgs {
        inherit system;
        overlays = [ rust-overlay.overlays.default ];
      };
      inherit (pkgs) lib;
      inherit (import ./nix/dependencies.nix { inherit pkgs; })
        buildLibraries runtimeLibraryPath runtimeTools;
      toolchain = pkgs.rust-bin.fromRustupToolchainFile ./rust-toolchain.toml;
      rustPlatform = pkgs.makeRustPlatform { cargo = toolchain; rustc = toolchain; };
      mkPackage = buildType: rustPlatform.buildRustPackage {
        inherit buildType;
        pname = "subsync-studio";
        version = (builtins.fromTOML (builtins.readFile ./Cargo.toml)).package.version;

        src = lib.fileset.toSource {
          root = ./.;
          fileset = lib.fileset.unions [
            ./Cargo.toml
            ./Cargo.lock
            ./LICENSE
            ./THIRD-PARTY-NOTICES
            ./src
            ./tests
            ./scripts/install.sh
            ./packaging/linux/com.bhyoo.SubsyncStudio.desktop
            ./packaging/linux/com.bhyoo.SubsyncStudio.metainfo.xml
            ./packaging/linux/com.bhyoo.SubsyncStudio.svg
          ];
        };
        cargoLock.lockFile = ./Cargo.lock;
        # CI runs the tests of the debug build in a job of its own.
        doCheck = buildType == "release";
        dontStrip = buildType != "release";
        nativeBuildInputs = [ pkgs.pkg-config pkgs.makeWrapper ];
        buildInputs = buildLibraries;

        # CI adds a folder with compiled dependencies to the sandbox. Cargo
        # compares times, so the sources must look newer than its contents and
        # the vendored crates older.
        postPatch = ''
          if [ -d "$NIX_BUILD_TOP/cargo-target" ]; then
            ln -s "$NIX_BUILD_TOP/cargo-target" target
            export CARGO_INCREMENTAL=0
            find . -type f -exec touch {} +
            find "$cargoDepsCopy" -exec touch --no-dereference --date=@1 {} +
          fi
        '';

        installPhase = ''
          runHook preInstall
          DESTDIR= PREFIX="$out" BINARY="target/${pkgs.stdenv.hostPlatform.rust.rustcTarget}/${buildType}/subsync-studio" \
            bash scripts/install.sh
          runHook postInstall
        '';

        postFixup = ''
          wrapProgram "$out/bin/subsync-studio" \
            ${lib.optionalString (buildType == "release") ''
              --prefix PATH : "${lib.makeBinPath runtimeTools}" \
              --prefix LD_LIBRARY_PATH : "${runtimeLibraryPath}"
            ''}
        '';

        meta = {
          description = "Subtitle synchronization and Matroska muxing app";
          homepage = "https://github.com/isac322/subsync-studio";
          license = lib.licenses.gpl3Plus;
          mainProgram = "subsync-studio";
          platforms = [ system ];
        };
      };
      package = mkPackage "release";
    in
    {
      packages.${system} = {
        default = package;
        subsync-studio = package;
      };

      # Fast enough for every change: the same package without optimizations and
      # without the media tools and libraries that it only needs at runtime.
      checks.${system}.default = mkPackage "debug";

      apps.${system}.default = {
        type = "app";
        program = lib.getExe package;
      };

      devShells.${system}.default = pkgs.mkShell {
        inputsFrom = [ package ];
        packages = [ toolchain ] ++ runtimeTools;
        shellHook = ''
          export LD_LIBRARY_PATH="${runtimeLibraryPath}''${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
        '';
      };
    };
}
