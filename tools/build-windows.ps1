$ErrorActionPreference = 'Stop'
$oldCompose = $env:QINGYI_COMPOSE
$oldFxc = $env:GPUI_FXC_PATH
Push-Location (Split-Path -Parent $PSScriptRoot)
try {
    if (-not $env:GPUI_FXC_PATH -and -not (Get-Command fxc.exe -ErrorAction SilentlyContinue)) {
        New-Item -ItemType Directory -Force target | Out-Null
        clang -municode -O2 tools/compile-shader.c -ld3dcompiler -o target/shader.exe
        if ($LASTEXITCODE -ne 0) { throw 'Shader driver failed to build' }
        $env:GPUI_FXC_PATH = (Resolve-Path target/shader.exe).Path
    }
    # GPUI places the swap chain above native children by default. Build a private
    # copy behind layered EDITs instead; never modify the shared cargo registry.
    $homeDir = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $HOME '.cargo' }
    $cache = Join-Path $homeDir 'registry/cache/index.crates.io-1949cf8c6b5b557f/gpui-0.2.2.crate'
    if (!(Test-Path -LiteralPath $cache)) {
        $triple = (rustc -vV | Where-Object { $_ -like 'host:*' }).Substring(6)
        cargo fetch --locked --target $triple
        if ($LASTEXITCODE -ne 0) { throw 'Could not fetch GPUI' }
    }
    if ((Get-FileHash -LiteralPath $cache).Hash -ne '979b45cfa6ec723b6f42330915a1b3769b930d02b2d505f9697f8ca602bee707') { throw 'Unexpected GPUI source' }
    $stage = New-Item -Type Directory -Force target/glass-src
    $native = Join-Path $stage.FullName 'gpui-0.2.2/src/platform/windows/directx_renderer.rs'
    $utf8 = New-Object System.Text.UTF8Encoding($false)
    # DirectComposition consumes premultiplied RGBA. Its destination alpha must
    # be attenuated just like RGB: a + previousAlpha * (1 - a). Adding both
    # alphas makes a translucent white panel go grey on a second draw.
    $above = 'CreateTargetForHwnd(hwnd, true)'
    $behind = 'CreateTargetForHwnd(hwnd, false)'
    $additive = 'desc.RenderTarget[0].DestBlendAlpha = D3D11_BLEND_ONE;'
    $over = 'desc.RenderTarget[0].DestBlendAlpha = D3D11_BLEND_INV_SRC_ALPHA;'
    $src = if (Test-Path -LiteralPath $native) { [IO.File]::ReadAllText($native) } else { '' }
    if (!$src.Contains($behind) -or $src.Contains($additive) -or ([regex]::Matches($src,[regex]::Escape($over))).Count -ne 3) {
        tar.exe -xf $cache -C $stage.FullName
        if ($LASTEXITCODE -ne 0) { throw 'Cannot unpack GPUI' }
        $src = [IO.File]::ReadAllText($native)
        if (!$src.Contains($above) -or ([regex]::Matches($src,[regex]::Escape($additive))).Count -ne 2) { throw 'GPUI renderer has changed' }
        [IO.File]::WriteAllText($native,$src.Replace($above,$behind).Replace($additive,$over),$utf8)
    }
    # A hidden window must never be shown as a side effect. GPUI restores every window
    # whose monitor went away (handle_display_change_msg) and applies a pending
    # placement on activate(); both would pop the keep-alive window onto the desktop
    # as a transparent, click-eating rectangle.
    $events = Join-Path $stage.FullName 'gpui-0.2.2/src/platform/windows/events.rs'
    $window = Join-Path $stage.FullName 'gpui-0.2.2/src/platform/windows/window.rs'
    $show = 'let _ = ShowWindow(handle, SW_SHOWNORMAL);'
    $showKept = 'if IsWindowVisible(handle).as_bool() { let _ = ShowWindow(handle, SW_SHOWNORMAL); }'
    $place = 'this.set_window_placement().log_err();'
    $placeKept = 'if unsafe { IsWindowVisible(hwnd).as_bool() } { this.set_window_placement().log_err(); }'
    $ev = [IO.File]::ReadAllText($events)
    if (!$ev.Contains($showKept)) {
        if (([regex]::Matches($ev,[regex]::Escape($show))).Count -ne 1) { throw 'GPUI display-change handler has changed' }
        [IO.File]::WriteAllText($events,$ev.Replace($show,$showKept),$utf8)
    }
    $wn = [IO.File]::ReadAllText($window)
    if (!$wn.Contains($placeKept)) {
        if (([regex]::Matches($wn,[regex]::Escape($place))).Count -ne 1) { throw 'GPUI activate handler has changed' }
        [IO.File]::WriteAllText($window,$wn.Replace($place,$placeKept),$utf8)
    }
    $local = $stage.FullName.Replace('\','/') + '/gpui-0.2.2'
    [IO.File]::WriteAllText((Join-Path $pwd 'target/glass.toml'),('paths = ["' + $local + '"]'),$utf8)
    $env:QINGYI_COMPOSE = 'layered'
    cargo --config target/glass.toml build --locked --release --message-format short
    if ($LASTEXITCODE -ne 0) { throw 'Release build failed' }
    cargo --config target/glass.toml test --locked --release --message-format short -- --nocapture
    if ($LASTEXITCODE -ne 0) { throw 'Tests failed' }
 } finally { $env:QINGYI_COMPOSE = $oldCompose; $env:GPUI_FXC_PATH = $oldFxc; Pop-Location }
