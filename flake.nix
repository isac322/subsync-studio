{
  description = "Subsync Studio, a subtitle synchronization app";

  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";

  outputs = { nixpkgs, ... }:
    let
      system = "x86_64-linux";
      pkgs = import nixpkgs { inherit system; };
      inherit (pkgs) lib;
      inherit (import ./nix/dependencies.nix { inherit pkgs; })
        buildLibraries runtimeLibraryPath runtimeTools;
      package = pkgs.rustPlatform.buildRustPackage {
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
            ./scripts/install.sh
            ./packaging/linux/com.bhyoo.SubsyncStudio.desktop
            ./packaging/linux/com.bhyoo.SubsyncStudio.metainfo.xml
            ./packaging/linux/com.bhyoo.SubsyncStudio.svg
          ];
        };
        cargoLock.lockFile = ./Cargo.lock;
        nativeBuildInputs = [ pkgs.pkg-config pkgs.makeWrapper ];
        buildInputs = buildLibraries;

        installPhase = ''
          runHook preInstall
          DESTDIR= PREFIX="$out" BINARY="target/${pkgs.stdenv.hostPlatform.rust.rustcTarget}/release/subsync-studio" \
            bash scripts/install.sh
          runHook postInstall
        '';

        postFixup = ''
          wrapProgram "$out/bin/subsync-studio" \
            --prefix PATH : "${lib.makeBinPath runtimeTools}" \
            --prefix LD_LIBRARY_PATH : "${runtimeLibraryPath}"
        '';

        meta = {
          description = "Subtitle synchronization and Matroska muxing app";
          homepage = "https://github.com/isac322/subsync-studio";
          license = lib.licenses.gpl3Plus;
          mainProgram = "subsync-studio";
          platforms = [ system ];
        };
      };
    in
    {
      packages.${system} = {
        default = package;
        subsync-studio = package;
      };

      apps.${system}.default = {
        type = "app";
        program = lib.getExe package;
      };

      devShells.${system}.default = pkgs.mkShell {
        inputsFrom = [ package ];
        packages = [ pkgs.cargo pkgs.rustc pkgs.rustfmt pkgs.clippy ] ++ runtimeTools;
        shellHook = ''
          export LD_LIBRARY_PATH="${runtimeLibraryPath}''${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
        '';
      };
    };
}
