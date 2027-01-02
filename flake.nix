{
  description = "Reticle — fast screenshot, annotation, OCR, and pinned preview tool";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixpkgs-unstable";
  };

  outputs =
    { self, nixpkgs }:
    let
      systems = [
        "x86_64-linux"
        "aarch64-linux"
      ];
      forAllSystems =
        f:
        nixpkgs.lib.genAttrs systems (
          system:
          f {
            pkgs = import nixpkgs { inherit system; };
          }
        );
      cargoToml = builtins.fromTOML (builtins.readFile ./Cargo.toml);
    in
    {
      packages = forAllSystems (
        { pkgs }:
        let
          runtimeLibs = with pkgs; [
            wayland
            libxkbcommon
            xorg.libX11
            xorg.libXcursor
            xorg.libXi
            xorg.libXrandr
            vulkan-loader
            libGL
          ];
          reticle = pkgs.rustPlatform.buildRustPackage {
            pname = "reticle";
            version = cargoToml.package.version;
            src = self;

            cargoLock.lockFile = ./Cargo.lock;
            doCheck = false;

            nativeBuildInputs = with pkgs; [
              makeWrapper
              pkg-config
            ];

            buildInputs = runtimeLibs;

            postInstall = ''
              install -Dm644 packaging/linux/io.github.novakr12.Reticle.desktop \
                "$out/share/applications/io.github.novakr12.Reticle.desktop"
              install -Dm644 packaging/linux/io.github.novakr12.Reticle.metainfo.xml \
                "$out/share/metainfo/io.github.novakr12.Reticle.metainfo.xml"
              install -Dm644 assets/reticle.svg \
                "$out/share/icons/hicolor/scalable/apps/io.github.novakr12.Reticle.svg"
              install -Dm644 LICENSE "$out/share/licenses/reticle/LICENSE"
            '';

            postFixup = ''
              wrapProgram "$out/bin/reticle" \
                --prefix LD_LIBRARY_PATH : "${pkgs.lib.makeLibraryPath runtimeLibs}" \
                --prefix PATH : "${pkgs.lib.makeBinPath [ pkgs.wl-clipboard ]}"
            '';

            meta = with pkgs.lib; {
              description = "Fast screenshot, annotation, OCR, and pinned preview tool";
              homepage = "https://github.com/novakr12/reticle";
              license = licenses.agpl3Plus;
              platforms = platforms.linux;
              mainProgram = "reticle";
            };
          };
        in
        {
          inherit reticle;
          default = reticle;
        }
      );

      apps = forAllSystems (
        { pkgs }:
        {
          default = {
            type = "app";
            program = "${self.packages.${pkgs.stdenv.hostPlatform.system}.default}/bin/reticle";
          };
        }
      );

      devShells = forAllSystems (
        { pkgs }:
        {
          default = pkgs.mkShell {
            inputsFrom = [ self.packages.${pkgs.stdenv.hostPlatform.system}.default ];
            packages = with pkgs; [
              cargo
              rustc
              rustfmt
              clippy
            ];
          };
        }
      );
    };
}
