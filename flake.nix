{
  description = "Musika — keyboard-driven Subsonic/Navidrome player (Rust + GPUI)";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
    kache = {
      url = "github:kunobi-ninja/kache/stable";
      inputs.nixpkgs.follows = "nixpkgs";
    };
  };

  outputs =
    {
      kache,
      self,
      nixpkgs,
    }:
    let
      system = "x86_64-linux";
      pkgs = import nixpkgs { inherit system; };

      # Skip kache's upstream checkPhase: its sandboxed rustdoc unit test
      # flakes under Nix builds while the release binary builds cleanly.
      kachePkg = kache.packages.${system}.default.overrideAttrs (_: {
        doCheck = false;
      });

      # App-scoped typeface: exposed to fontconfig through XDG_DATA_DIRS (by
      # the wrapper below and the dev shell), never installed system-wide.
      # Overused Grotesk stands in for the unpackaged Bricolage Grotesque and
      # is the single face for wordmark, lyrics and body (Theme.fonts).
      fonts = with pkgs; [
        overused-grotesk
      ];
      fontDataDirs = pkgs.lib.makeSearchPath "share" fonts;

      # Audio-only FFmpeg for the Navidrome client. Musika only decodes music
      # bytes served by /rest/stream (or a downloaded file), so encoders,
      # muxers, video/subtitle codecs, devices, playback programs and every
      # external codec library are unreachable. Keep the component allow-list
      # below in sync with docs/MPV.md.
      ffmpegAudio =
        (pkgs.ffmpeg-headless.override {
          withGnutls = false;
          withAlsa = false;
          withAmf = false;
          withAom = false;
          withAribb24 = false;
          withAribcaption = false;
          withAss = false;
          withAvisynth = false;
          withBluray = false;
          withBs2b = false;
          withBzlib = false;
          withCaca = false;
          withCdio = false;
          withChromaprint = false;
          withCodec2 = false;
          withCuda = false;
          withCudaLLVM = false;
          withCudaNVCC = false;
          withCuvid = false;
          withDav1d = false;
          withDavs2 = false;
          withDc1394 = false;
          withDrm = false;
          withDvdnav = false;
          withDvdread = false;
          withFdkAac = false;
          withNvcodec = false;
          withFlite = false;
          withFontconfig = false;
          withFreetype = false;
          withFrei0r = false;
          withFribidi = false;
          withGme = false;
          withGmp = false;
          withGsm = false;
          withHarfbuzz = false;
          withIlbc = false;
          withJack = false;
          withJxl = false;
          withKvazaar = false;
          withLadspa = false;
          withLc3 = false;
          withLcevcdec = false;
          withLcms2 = false;
          withLzma = false;
          withModplug = false;
          withMp3lame = false;
          withMysofa = false;
          withNpp = false;
          withNvdec = false;
          withNvenc = false;
          withOpenal = false;
          withOpenapv = false;
          withOpencl = false;
          withOpencoreAmrnb = false;
          withOpencoreAmrwb = false;
          withOpengl = false;
          withOpenh264 = false;
          withOpenjpeg = false;
          withOpenmpt = false;
          withOpus = false;
          withPlacebo = false;
          withPulse = false;
          withQrencode = false;
          withQuirc = false;
          withRav1e = false;
          withRist = false;
          withRtmp = false;
          withRubberband = false;
          withSamba = false;
          withSdl2 = false;
          withShaderc = false;
          withShine = false;
          withSnappy = false;
          withSoxr = false;
          withSpeex = false;
          withSrt = false;
          withSsh = false;
          withSvg = false;
          withSvtav1 = false;
          withTensorflow = false;
          withTheora = false;
          withTwolame = false;
          withUavs3d = false;
          withV4l2 = false;
          withV4l2M2m = false;
          withVaapi = false;
          withVdpau = false;
          withVidStab = false;
          withVmaf = false;
          withVoAmrwbenc = false;
          withVorbis = false;
          withVpl = false;
          withVpx = false;
          withVulkan = false;
          withVvenc = false;
          withWebp = false;
          withWhisper = false;
          withX264 = false;
          withX265 = false;
          withXavs = false;
          withXavs2 = false;
          withXcb = false;
          withXcbShape = false;
          withXcbShm = false;
          withXcbxfixes = false;
          withXevd = false;
          withXeve = false;
          withXlib = false;
          withXml2 = false;
          withXvid = false;
          withZimg = false;
          withZmq = false;
          withZlib = false;
          withZvbi = false;
          buildFfmpeg = false;
          buildFfplay = false;
          buildFfprobe = false;
          withDocumentation = false;
          withManPages = false;
          withHtmlDoc = false;
          withPodDoc = false;
          withTxtDoc = false;
        }).overrideAttrs
          (old: {
            # HTTPS through OpenSSL: it is already in the app closure, while
            # GnuTLS would add p11-kit/libunbound/nettle for no benefit.
            buildInputs = (old.buildInputs or [ ]) ++ [ pkgs.openssl ];
            doCheck = false;
            doInstallCheck = false;
            # FFmpeg 9 builds its test programs during `all`; the package ships
            # libraries only. Pinned to the flake's ffmpeg-headless 9.0.1;
            # recheck this block on an FFmpeg bump.
            postPatch = (old.postPatch or "") + ''
              printf '\nTESTOBJS :=\nTESTPROGS :=\nHOSTPROGS :=\n' >> ffbuild/common.mak
            '';
            configureFlags = (old.configureFlags or [ ]) ++ [
              "--disable-everything"
              "--enable-network"
              "--enable-openssl"
              "--enable-protocol=file,http,https,tcp,tls"
              # Music containers Navidrome serves (originals + transcodes).
              "--enable-demuxer=aac,ac3,aiff,ape,asf,au,caf,dsf,dts,dtshd,eac3,flac,loas,matroska,mp3,mpc,mpc8,mov,ogg,tta,w64,wav,wv"
              # Audio decoders only; all PCM variants stay for WAV/AIFF/CAF.
              "--enable-decoder=aac,aac_fixed,aac_latm,ac3,ac3_fixed,alac,ape,dca,dsd_lsbf,dsd_lsbf_planar,dsd_msbf,dsd_msbf_planar,eac3,flac,mlp,mp1,mp1float,mp2,mp2float,mp3,mp3float,mpc7,mpc8,opus,pcm_alaw,pcm_bluray,pcm_dvd,pcm_f16le,pcm_f24le,pcm_f32be,pcm_f32le,pcm_f64be,pcm_f64le,pcm_lxf,pcm_mulaw,pcm_s16be,pcm_s16be_planar,pcm_s16le,pcm_s16le_planar,pcm_s24be,pcm_s24daud,pcm_s24le,pcm_s24le_planar,pcm_s32be,pcm_s32le,pcm_s32le_planar,pcm_s64be,pcm_s64le,pcm_s8,pcm_s8_planar,pcm_sga,pcm_u16be,pcm_u16le,pcm_u24be,pcm_u24le,pcm_u32be,pcm_u32le,pcm_u8,pcm_vidc,speex,truehd,tta,vorbis,wavpack,wmalossless,wmapro,wmav1,wmav2,wmavoice"
              "--enable-parser=aac,aac_latm,ac3,dca,flac,mpegaudio,opus,vorbis"
              # ReplayGain (volume), Equalizer APO (the rest) and conversion.
              "--enable-filter=volume,equalizer,lowshelf,highshelf,lowpass,highpass,bandpass,bandreject,firequalizer,aresample,aformat,anull,atrim,abuffer,abuffersink"
              "--enable-bsf=aac_adtstoasc,extract_extradata,null"
            ];
          });

      # PipeWire client library for MPV's `--ao=pipewire`. The system PipeWire
      # daemon is the server; Musika only needs libpipewire plus the SPA
      # conversion plugins, so the server-side integrations (GStreamer,
      # libcamera, BlueZ, PulseAudio, JACK, V4L2, Avahi, RAOP, ROC, WebRTC,
      # systemd/logind/udev, ALSA/FFmpeg SPA modules) are not built.
      pipewireAudio =
        (pkgs.pipewire.override {
          enableSystemd = false;
          zeroconfSupport = false;
          raopSupport = false;
          rocSupport = false;
          x11Support = false;
          bluezSupport = false;
          ffadoSupport = false;
          vulkanSupport = false;
          onnxruntimeSupport = false;
        }).overrideAttrs
          (old: {
            outputs = [
              "out"
              "dev"
            ];
            doCheck = false;
            doInstallCheck = false;
            nativeBuildInputs = [
              pkgs.meson
              pkgs.ninja
              pkgs.pkg-config
              pkgs.python3
            ];
            buildInputs = [ pkgs.glib ];
            mesonFlags = [
              "-Ddocs=disabled"
              "-Dman=disabled"
              "-Dexamples=disabled"
              "-Dtests=disabled"
              "-Dinstalled_tests=disabled"
              "-Dpipewire-alsa=disabled"
              "-Dpipewire-jack=disabled"
              "-Dpipewire-v4l2=disabled"
              "-Djack=disabled"
              "-Dalsa=disabled"
              "-Dbluez5=disabled"
              "-Dvulkan=disabled"
              "-Dx11=disabled"
              "-Dx11-xfixes=disabled"
              "-Dlibcamera=disabled"
              "-Dlibpulse=disabled"
              "-Dffmpeg=disabled"
              "-Dpw-cat=disabled"
              "-Dpw-cat-ffmpeg=disabled"
              "-Dgstreamer=disabled"
              "-Dgstreamer-device-provider=disabled"
              "-Dudev=disabled"
              "-Dlogind=disabled"
              "-Dlibsystemd=disabled"
              "-Dsystemd-system-service=disabled"
              "-Dsystemd-user-service=disabled"
              "-Dselinux=disabled"
              "-Dlibffado=disabled"
              "-Dsndfile=disabled"
              "-Dlibmysofa=disabled"
              "-Dlibusb=disabled"
              "-Dreadline=disabled"
              "-Dfftw=disabled"
              "-Debur128=disabled"
              "-Dopus=disabled"
              "-Dlibcanberra=disabled"
              "-Droc=disabled"
              "-Davahi=disabled"
              "-Draop=disabled"
              "-Dcompress-offload=disabled"
              "-Dsnap=disabled"
              "-Ddbus=disabled"
              "-Dgsettings=disabled"
              "-Dgsettings-pulse-schema=disabled"
              "-Dlegacy-rtkit=false"
              "-Dflatpak=disabled"
              "-Davb=disabled"
              "-Donnxruntime=disabled"
              "-Decho-cancel-webrtc=disabled"
              "-Dv4l2=disabled"
              "-Dlv2=disabled"
              "-Dsession-managers="
              "-Dudevrulesdir=lib/udev/rules.d"
              "-Drlimits-install=false"
              "-Dsdl2=disabled"
              "-Dsysconfdir=/etc"
            ];
          });

      # Audio-only MPV: keeps the PipeWire + ALSA outputs, lavfi EQ,
      # ReplayGain and gapless playback. Video/GUI/scripting/disc/archive
      # paths are off, and the shipped scripts/font (umpv, identify, subfont)
      # are not installed: they only pulled Python and FreeFont into the
      # runtime closure.
      mpvAudio =
        (pkgs.mpv-unwrapped.override {
          ffmpeg = ffmpegAudio;
          pipewire = pipewireAudio;
          pipewireSupport = true;
          alsaSupport = true;
          pulseSupport = false;
          jackaudioSupport = false;
          openalSupport = false;
          waylandSupport = false;
          x11Support = false;
          drmSupport = false;
          vulkanSupport = false;
          vaapiSupport = false;
          vdpauSupport = false;
          sdl2Support = false;
          sixelSupport = false;
          cacaSupport = false;
          cmsSupport = false;
          archiveSupport = false;
          bluraySupport = false;
          cddaSupport = false;
          dvbinSupport = false;
          dvdnavSupport = false;
          javascriptSupport = false;
          rubberbandSupport = false;
          vapoursynthSupport = false;
          zimgSupport = false;
        }).overrideAttrs
          (old: {
            outputs = [
              "out"
              "dev"
            ];
            mesonFlags = (old.mesonFlags or [ ]) ++ [
              "-Dlua=disabled"
              "-Dlibmpv=false"
              "-Dcplayer=true"
              "-Duchardet=disabled"
              "-Dzlib=disabled"
              "-Diconv=disabled"
              "-Djpeg=disabled"
              "-Dlcms2=disabled"
              "-Dx11-clipboard=disabled"
              "-Dlibavdevice=disabled"
              "-Dcplugins=enabled"
              "-Dmanpage-build=disabled"
              "-Dbuild-date=false"
            ];
            postInstall = ''
              mkdir -p $out/share/mpv
            '';
          });


      musika = pkgs.rustPlatform.buildRustPackage {
        pname = "musika";
        version = (pkgs.lib.importTOML ./Cargo.toml).package.version;

        # Whitelist the inputs the build actually reads. A denylist leaked
        # third-party checkouts (DankMaterialShell/, noctalia/), local runtime
        # state (*.db, .env) and editor leftovers into the store copy on every
        # build; only Rust sources, manifests, migrations, vendored patches and
        # the packaging assets are kept.
        src = pkgs.lib.cleanSourceWith {
          src = ./.;
          filter =
            path: type:
            let
              rel = pkgs.lib.removePrefix (toString ./. + "/") (toString path);
              # Only files the build actually reads belong here: adding
              # README/LICENSE would invalidate the source hash on every doc
              # edit and force a full release rebuild.
              file = builtins.elem rel [
                "Cargo.toml"
                "Cargo.lock"
                "build.rs"
                "clippy.toml"
                "musika.desktop"
              ];
              tree = [
                "src"
                "examples"
                "scripts"
                "vendor"
                "migrations"
                "migrations_artist_user"
                "migrations_colors"
                "migrations_covers"
                "migrations_download"
                "migrations_library"
                "migrations_lyrics"
                "migrations_media"
                "migrations_playlist"
                "migrations_search"
              ];
              inside = name: rel == name || pkgs.lib.hasPrefix (name + "/") rel;
              keep = builtins.any inside tree;
            in
            (type == "directory" && keep) || (type == "regular" && (file || keep));
        };

        cargoLock.lockFile = ./Cargo.lock;

        # Packaging is the release profile only. Tests run in the dev shell/CI;
        # skipping the test-profile rebuild keeps nix builds fast.
        #
        # The shipped core is a long-lived process: fat LTO / one codegen unit
        # is the repo's release profile and produces a much smaller, faster
        # starting binary than thin/4. The extra link time is paid once here.
        doCheck = false;
        CARGO_PROFILE_RELEASE_LTO = "fat";
        CARGO_PROFILE_RELEASE_CODEGEN_UNITS = "1";

        nativeBuildInputs = [
          pkgs.pkg-config
          pkgs.makeWrapper
          pkgs.librsvg # rsvg-convert for the hicolor PNG sizes
          pkgs.desktop-file-utils # desktop-file-validate
        ];

        buildInputs = [
          pkgs.openssl
          pkgs.sqlite
          pkgs.libglvnd
          # GPUI display/font/Vulkan dependencies.
          pkgs.wayland
          pkgs.libxkbcommon
          pkgs.libx11
          pkgs.libxcursor
          pkgs.libxrandr
          pkgs.libxi
          pkgs.libxcb
          pkgs.fontconfig
          pkgs.freetype
          pkgs.vulkan-loader
        ];

        # The sandbox has no /etc/ssl; reqwest builds a client even in tests.
        SSL_CERT_FILE = "${pkgs.cacert}/etc/ssl/certs/ca-bundle.crt";

        # ARC-41: refuse an unbaked icon asset before compiling.
        preBuild = ''
          sh scripts/check-icons.sh
        '';

        # Wrap by hand: add the app font, the audio-only mpv runtime binary,
        # the certificate bundle and (for the GPUI child only) the
        # Wayland/Vulkan runtime libraries.
        #
        # The headless `musika` core spawns `mpvAudio` over Unix-socket JSON
        # IPC and never loads a GUI library itself; it only spawns the wrapped
        # `musika-ui` sibling. Keeping the GPU/Wayland path on that UI wrapper
        # alone avoids leaking a display stack into headless daemons.
        postInstall = ''
          wrapProgram $out/bin/musika \
            --prefix PATH : ${pkgs.lib.makeBinPath [ mpvAudio ]} \
            --prefix XDG_DATA_DIRS : ${fontDataDirs} \
            --set-default MUSIKA_MPV_BIN ${mpvAudio}/bin/mpv \
            --set-default SSL_CERT_FILE ${pkgs.cacert}/etc/ssl/certs/ca-bundle.crt \
            --set-default MUSIKA_ASSET_DIR $out/share/musika

          wrapProgram $out/bin/musika-ui \
            --prefix XDG_DATA_DIRS : ${fontDataDirs} \
            --prefix LD_LIBRARY_PATH : ${
              pkgs.lib.makeLibraryPath [
                pkgs.wayland
                pkgs.libxkbcommon
                pkgs.libx11
                pkgs.libxcursor
                pkgs.libxrandr
                pkgs.libxi
                pkgs.libxcb
                pkgs.fontconfig
                pkgs.freetype
                pkgs.libglvnd
                pkgs.vulkan-loader
              ]
            } \
            --set-default SSL_CERT_FILE ${pkgs.cacert}/etc/ssl/certs/ca-bundle.crt \
            --set-default MUSIKA_ASSET_DIR $out/share/musika

          # Runtime SVG assets: icons resolve through MUSIKA_ASSET_DIR/icons,
          # not through the build directory.
          install -d $out/share/musika/icons
          install -m644 src/icons/*.svg $out/share/musika/icons/

          # Desktop entry (PKG-1): launchers, docks, MIME data dirs.
          install -Dm644 musika.desktop $out/share/applications/musika.desktop
          ${pkgs.desktop-file-utils}/bin/desktop-file-validate \
            $out/share/applications/musika.desktop

          # Application icon (PKG-1): hicolor theme, scalable + the full PNG
          # size ladder desktops ask for (16..512).
          install -Dm644 src/icons/musika.svg \
            $out/share/icons/hicolor/scalable/apps/musika.svg
          for size in 16 24 32 48 64 128 256 512; do
            install -d $out/share/icons/hicolor/''${size}x''${size}/apps
            ${pkgs.librsvg}/bin/rsvg-convert -w $size -h $size \
              src/icons/musika.svg \
              -o $out/share/icons/hicolor/''${size}x''${size}/apps/musika.png
          done
        '';

        meta = {
          description = "Keyboard-driven Subsonic/Navidrome player";
          mainProgram = "musika";
        };
      };
    in
    {
      packages.${system} = {
        default = musika;
        musika = musika;
        mpvAudio = mpvAudio;
      };

      apps.${system}.default = {
        type = "app";
        program = "${musika}/bin/musika";
      };

      devShells.${system}.default = pkgs.mkShell {
        nativeBuildInputs = with pkgs; [
          pkg-config
        ];

        # Should be a proper way to organize this, perhaps when in build time to actually adjust
        # the shell, since it exposes all, in case which can, or cannot, be used at all.
        buildInputs =
          [
            kachePkg
          ]
          ++ (with pkgs; [
            rustc
            cargo
            rust-analyzer
            sqlite
            sqlite-analyzer
            sqls
            rustfmt
            libglvnd
            mpvAudio
            # Fixture encoder for scripts/check-mpv-lean.sh: the shipped
            # ffmpegAudio has no encoders/programs, the dev shell does.
            ffmpeg-headless
            openssl
            sqlx-cli
            clippy
            vulkan-tools # vulkaninfo for test::benchmark::vulkan_probe
            # GPUI (Zed) display/font/Vulkan runtime dependencies.
            wayland
            wayland-protocols
            libxkbcommon
            libx11
            libxcursor
            libxrandr
            libxi
            libxcb
            fontconfig
            freetype
            vulkan-loader
          ]);

        LD_LIBRARY_PATH = pkgs.lib.makeLibraryPath (
          with pkgs;
          [
            wayland
            libxkbcommon
            libx11
            libxcursor
            libxrandr
            libxi
            libxcb
            fontconfig
            freetype
            libglvnd
            vulkan-loader
          ]
        );

        shellHook = ''
          export XDG_DATA_DIRS="${fontDataDirs}''${XDG_DATA_DIRS:+:$XDG_DATA_DIRS}"
          export MUSIKA_MPV_BIN="${mpvAudio}/bin/mpv"
          export RUSTC_WRAPPER="${kachePkg}/bin/kache"
        '';
      };
    };
}
