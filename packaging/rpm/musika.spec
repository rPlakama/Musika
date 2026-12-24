%global debug_package %{nil}

Name:           musika
Version:        %{version}
Release:        1%{?dist}
Summary:        Keyboard-driven Subsonic/Navidrome music player
License:        GPL-2.0-or-later
URL:            https://github.com/rPlakama/musika
ExclusiveArch:  x86_64

Requires:       vulkan-loader
Requires:       pipewire-libs
Requires:       alsa-lib
Requires:       ffmpeg-free-libs

%description
Musika is a keyboard-driven Subsonic/Navidrome client built in Rust with a
headless core daemon (musika) and a GPUI child interface (musika-ui).

%install
install -Dm755 "%{srcdir}/target/release/musika" "%{buildroot}%{_bindir}/musika"
install -Dm755 "%{srcdir}/target/release/musika-ui" "%{buildroot}%{_bindir}/musika-ui"

install -d "%{buildroot}%{_datadir}/musika/icons"
install -m644 "%{srcdir}/src/icons/"*.svg "%{buildroot}%{_datadir}/musika/icons/"

install -Dm644 "%{srcdir}/musika.desktop" "%{buildroot}%{_datadir}/applications/musika.desktop"
desktop-file-validate "%{buildroot}%{_datadir}/applications/musika.desktop"

install -Dm644 "%{srcdir}/src/icons/musika.svg" "%{buildroot}%{_datadir}/icons/hicolor/scalable/apps/musika.svg"
for size in 16 24 32 48 64 128 256 512; do
    install -d "%{buildroot}%{_datadir}/icons/hicolor/${size}x${size}/apps"
    rsvg-convert -w "${size}" -h "${size}" \
        "%{srcdir}/src/icons/musika.svg" \
        -o "%{buildroot}%{_datadir}/icons/hicolor/${size}x${size}/apps/musika.png"
done

install -Dm644 "%{srcdir}/LICENSE" "%{buildroot}%{_licensedir}/%{name}/LICENSE"
install -Dm644 "%{srcdir}/README.md" "%{buildroot}%{_docdir}/%{name}/README.md"

%files
%{_bindir}/musika
%{_bindir}/musika-ui
%{_datadir}/musika/
%{_datadir}/applications/musika.desktop
%{_datadir}/icons/hicolor/scalable/apps/musika.svg
%{_datadir}/icons/hicolor/*/apps/musika.png
%dir %{_licensedir}/%{name}
%license %{_licensedir}/%{name}/LICENSE
%dir %{_docdir}/%{name}
%doc %{_docdir}/%{name}/README.md
