#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
#
# screenshots.sh - regenerate the desktop screenshots in docs/images/desktop/.
#
# The pictures come from the mock backend of the GTK app (`tether --mock`,
# cargo feature `mock`), which shows invented data only. Nothing here talks to
# a real phone, to tetherd or to your desktop session:
#
#   * the app runs on a private Xvfb display that this script starts itself;
#     your own $DISPLAY is never used (the environment is scrubbed with
#     `env -i` before anything graphical starts);
#   * it runs inside a private session bus (`dbus-run-session`);
#   * HOME, TMPDIR and all XDG directories point into one `mktemp -d` scratch
#     directory, which is removed on exit together with every process started
#     here.
#
# Usage:   docs/tools/screenshots.sh
#
# Environment:
#   TETHER_BIN     use this `tether` binary (built with `--features mock`)
#                  instead of building one with cargo
#   SHOTS_SCENES   space-separated subset of "main fresh pair webcam call"
#                  (default: all); see the scene_* functions below
#   SHOTS_OUT      output directory (default: docs/images/desktop)
#
# Needs: Xvfb, dbus-run-session, metacity, xdotool, xprop, xdpyinfo, xsetroot,
# gapplication, ImageMagick (import, convert, identify); cargo unless TETHER_BIN is set.
# Optional: pngquant or optipng (smaller files).
#
# The clicks use coordinates relative to the content of a window (without the
# shadow). They depend on the window size below and on the layout of the app;
# when a view changes, adjust the variables in the "Click targets" block.

set -eu

# --- Sizes -------------------------------------------------------------------
SCREEN_W=1600
SCREEN_H=1100
WIN_W=1100          # main window, logical pixels
WIN_H=720
OVERVIEW_H=840      # taller main window for overview.png (shows "Phone screen")

# --- Click targets (x y, relative to the window content) -----------------------
TAB_Y=27            # the view switcher in the header bar
TAB_OVERVIEW_X=350
TAB_MESSAGES_X=470
TAB_CALLS_X=590
TAB_APPS_X=710
TAB_PHOTOS_X=830
TAB_FILES_X=950
THREAD_X=410        # fourth thread in the Messages list (a group conversation)
THREAD_Y=300
CONTENT_X=680       # over the media card: wheel steps there scroll the overview
CONTENT_Y=400
# "Set up" in the "Phone screen" row, main window at WIN_W x OVERVIEW_H,
# overview scrolled to the top, "Missed calls" row present (fresh start).
ENHANCED_SETUP_X=960
ENHANCED_SETUP_Y=792
# Overview at WIN_W x WIN_H after WEBCAM_SCROLL wheel steps down, after the
# Calls tab has been visited (its "Missed calls" row is gone by then).
WEBCAM_SCROLL=8
WEBCAM_SWITCH_X=988     # the "Use as webcam" switch
WEBCAM_SWITCH_Y=310
VCAM_SETUP_X=955        # "Set up..." in the "Virtual camera" row
VCAM_SETUP_Y=373
# Incoming-call banner (400 x 194).
BANNER_ANSWER_X=294     # "Answer on PC"
BANNER_ANSWER_Y=119

# --- Mock ----------------------------------------------------------------------
APP_ID=org.tether.Tether.Mock
PHONE_PREFIX=5b7a       # unique prefix of the mock phone's device id

here=$(cd "$(dirname "$0")" && pwd)
repo=$(cd "$here/../.." && pwd)

die() {
    echo "screenshots.sh: $*" >&2
    exit 1
}

need() {
    for tool in "$@"; do
        command -v "$tool" >/dev/null 2>&1 || die "missing tool: $tool"
    done
}

# =============================================================================
# Outer half: build, scratch directory, Xvfb, then re-run this script inside a
# private session bus with a scrubbed environment.
# =============================================================================

outer_cleanup() {
    status=$?
    trap - EXIT INT TERM HUP
    if [ -n "${xvfb_pid:-}" ]; then
        kill "$xvfb_pid" 2>/dev/null || true
        wait "$xvfb_pid" 2>/dev/null || true
    fi
    if [ -n "${scratch:-}" ] && [ -d "$scratch" ]; then
        rm -rf "$scratch"
    fi
    exit "$status"
}

# Start Xvfb on a free display number >= 99. Sets xvfb_pid and display.
# The display counts as ours only when its lock file carries our Xvfb's pid.
start_xvfb() {
    n=99
    while [ "$n" -lt 140 ]; do
        if [ -e "/tmp/.X11-unix/X$n" ] || [ -e "/tmp/.X$n-lock" ]; then
            n=$((n + 1))
            continue
        fi
        Xvfb ":$n" -screen 0 "${SCREEN_W}x${SCREEN_H}x24" -nolisten tcp \
            >"$scratch/xvfb.log" 2>&1 &
        xvfb_pid=$!
        tries=0
        while [ "$tries" -lt 50 ] && kill -0 "$xvfb_pid" 2>/dev/null; do
            if [ -e "/tmp/.X$n-lock" ] && [ -e "/tmp/.X11-unix/X$n" ]; then
                lock_pid=$(tr -d ' ' <"/tmp/.X$n-lock")
                if [ "$lock_pid" = "$xvfb_pid" ]; then
                    display=":$n"
                    return 0
                fi
                break
            fi
            sleep 0.1
            tries=$((tries + 1))
        done
        kill "$xvfb_pid" 2>/dev/null || true
        wait "$xvfb_pid" 2>/dev/null || true
        xvfb_pid=
        n=$((n + 1))
    done
    return 1
}

outer() {
    need Xvfb dbus-run-session metacity xdotool xprop xdpyinfo xsetroot \
        gapplication import convert identify

    out=${SHOTS_OUT:-$repo/docs/images/desktop}
    mkdir -p "$out"
    out=$(cd "$out" && pwd)

    # Build first: the scratch directory and the display come after anything
    # that can take minutes.
    if [ -n "${TETHER_BIN:-}" ]; then
        [ -x "$TETHER_BIN" ] || die "TETHER_BIN is not executable: $TETHER_BIN"
        bin_src=$TETHER_BIN
    else
        need cargo
        (cd "$repo/desktop" && cargo build -p tether-gtk --features mock)
        bin_src=$repo/desktop/target/debug/tether
    fi

    xvfb_pid=
    scratch=
    trap outer_cleanup EXIT
    trap 'exit 130' INT
    trap 'exit 143' TERM HUP
    scratch=$(mktemp -d "${TMPDIR:-/tmp}/tether-shots.XXXXXX")
    mkdir -p "$scratch/home" "$scratch/config/tether" "$scratch/data" \
        "$scratch/cache" "$scratch/state" "$scratch/tmp" "$scratch/run" \
        "$scratch/out"
    chmod 700 "$scratch/run"

    # A private copy, so a concurrent cargo build cannot swap the binary
    # (for example for one without the `mock` feature) half-way through.
    cp "$bin_src" "$scratch/tether"

    # Window size and software video decoding for the mock app only.
    cat >"$scratch/config/tether/gtk.toml" <<EOF
show_tray = false
window_width = $WIN_W
window_height = $WIN_H
mirror_software_decoding = true
EOF

    start_xvfb || die "could not start Xvfb: no virtual display, not continuing"
    if [ "$display" = "${DISPLAY:-}" ]; then
        die "the virtual display equals the caller's DISPLAY, not continuing"
    fi
    # Belt and braces: the display answers and has the size we asked for.
    dims=$(DISPLAY=$display xdpyinfo | sed -n 's/^ *dimensions: *\([0-9x]*\) pixels.*/\1/p')
    if [ "$dims" != "${SCREEN_W}x${SCREEN_H}" ]; then
        die "display $display is not our Xvfb (dimensions '$dims')"
    fi

    # Nothing of the caller's session goes past this point: no DISPLAY,
    # WAYLAND_DISPLAY, XAUTHORITY, DBUS_SESSION_BUS_ADDRESS or XDG directory.
    env -i \
        PATH="$PATH" \
        LANG=C.UTF-8 \
        TZ=UTC \
        HOME="$scratch/home" \
        TMPDIR="$scratch/tmp" \
        XDG_CONFIG_HOME="$scratch/config" \
        XDG_DATA_HOME="$scratch/data" \
        XDG_CACHE_HOME="$scratch/cache" \
        XDG_STATE_HOME="$scratch/state" \
        XDG_RUNTIME_DIR="$scratch/run" \
        DISPLAY="$display" \
        GDK_BACKEND=x11 \
        GSK_RENDERER=cairo \
        LIBGL_ALWAYS_SOFTWARE=1 \
        GTK_A11Y=none \
        NO_AT_BRIDGE=1 \
        GSETTINGS_BACKEND=memory \
        ADW_DEBUG_COLOR_SCHEME=prefer-light \
        ADW_DISABLE_PORTAL=1 \
        GTK_USE_PORTAL=0 \
        GDK_DEBUG=no-portals \
        SHOTS_INNER=1 \
        SHOTS_SCRATCH="$scratch" \
        SHOTS_XVFB_PID="$xvfb_pid" \
        SHOTS_SCENES="${SHOTS_SCENES:-main fresh pair webcam call}" \
        dbus-run-session -- sh "$here/screenshots.sh" 2>"$scratch/session.log" || {
        grep -v 'xdg-desktop-portal' "$scratch/session.log" >&2 || true
        die "the screenshot session failed; nothing was written to $out"
    }

    # Only a complete run replaces the published pictures.
    count=0
    for png in "$scratch"/out/*.png; do
        [ -e "$png" ] || continue
        mv "$png" "$out/"
        count=$((count + 1))
    done
    echo "screenshots.sh: $count screenshots written to $out"
}

# =============================================================================
# Inner half: runs on the virtual display, inside the private bus.
# =============================================================================

app_pid=
wm_pid=
app_t0=0

inner_cleanup() {
    status=$?
    trap - EXIT INT TERM HUP
    stop_app
    if [ -n "$wm_pid" ]; then
        kill "$wm_pid" 2>/dev/null || true
        wait "$wm_pid" 2>/dev/null || true
    fi
    exit "$status"
}

# Refuse to work on anything but the Xvfb the outer half started.
assert_virtual_display() {
    n=${DISPLAY#:}
    lock_pid=$(tr -d ' ' <"/tmp/.X$n-lock" 2>/dev/null || true)
    if [ -z "$lock_pid" ] || [ "$lock_pid" != "$SHOTS_XVFB_PID" ]; then
        die "DISPLAY=$DISPLAY is not the Xvfb started by this script"
    fi
    xdpyinfo >/dev/null 2>&1 || die "virtual display $DISPLAY does not answer"
}

# launch [VAR=value ...]: start the mock app and wait for its main window.
# Without TETHER_MOCK_QUIET=1 the mock pops its scripted pair request at 8 s
# and reply requests later; the first fake call is pushed out of the way and
# the fake phone screen does not rotate unless a scene says otherwise.
launch() {
    env TETHER_MOCK_FIRST_CALL=9999 TETHER_MOCK_ROTATE=0 \
        "$@" "$SHOTS_SCRATCH/tether" --mock >"$SHOTS_SCRATCH/app.log" 2>&1 &
    app_pid=$!
    app_t0=$(date +%s)
    main=$(wait_window '^Tetheron$') || {
        cat "$SHOTS_SCRATCH/app.log" >&2
        die "the mock app did not show its window (built without --features mock?)"
    }
    sleep 2
    xdotool windowactivate "$main"
    park_pointer
    sleep 0.5
}

stop_app() {
    if [ -n "$app_pid" ]; then
        kill "$app_pid" 2>/dev/null || true
        wait "$app_pid" 2>/dev/null || true
        app_pid=
    fi
}

# wait_window REGEX: print the id of the visible window with that title.
wait_window() {
    tries=0
    while [ "$tries" -lt 150 ]; do
        id=$(xdotool search --onlyvisible --name "$1" 2>/dev/null | tail -n 1 || true)
        if [ -n "$id" ]; then
            echo "$id"
            return 0
        fi
        if [ -n "$app_pid" ] && ! kill -0 "$app_pid" 2>/dev/null; then
            return 1
        fi
        sleep 0.2
        tries=$((tries + 1))
    done
    return 1
}

# Seconds since the app started; the mock's script runs on that clock.
elapsed() {
    echo $(($(date +%s) - app_t0))
}

# until_t SECONDS: sleep until that many seconds after the app started.
until_t() {
    while [ "$(elapsed)" -lt "$1" ]; do
        sleep 0.2
    done
}

# Toasts of the mock's script, counted from the start of the app: the file
# from the phone is complete at 38 s ("Received ...", 8 s) and a phone
# clipboard arrives at 45 s and every 120 s ("Copied from ...", a few
# seconds, queued behind the first). Wait them out instead of photographing
# them.
avoid_toast() {
    t=$(elapsed)
    m=$((t % 120))
    if [ "$t" -ge 36 ] && [ "$t" -lt 56 ]; then
        until_t 56
    elif [ "$t" -ge 118 ] && { [ "$m" -ge 118 ] || [ "$m" -lt 8 ]; }; then
        sleep $(((128 - m) % 120))
    fi
}

# geometry WINDOW: content box of a window on the screen, without the
# client-side shadow (_GTK_FRAME_EXTENTS). Sets gx gy gw gh and ext_l ext_t.
geometry() {
    X=0 Y=0 WIDTH=0 HEIGHT=0
    eval "$(xdotool getwindowgeometry --shell "$1")"
    ext=$(xprop -id "$1" _GTK_FRAME_EXTENTS 2>/dev/null |
        sed -n 's/^.*= *//p' | tr -d ' ')
    ext_l=0 ext_r=0 ext_t=0 ext_b=0
    if [ -n "$ext" ]; then
        ext_l=${ext%%,*}
        rest=${ext#*,}
        ext_r=${rest%%,*}
        rest=${rest#*,}
        ext_t=${rest%%,*}
        ext_b=${rest#*,}
    fi
    gx=$((X + ext_l))
    gy=$((Y + ext_t))
    gw=$((WIDTH - ext_l - ext_r))
    gh=$((HEIGHT - ext_t - ext_b))
}

# Pointer out of every window: no hover highlight, no tooltip.
park_pointer() {
    xdotool mousemove $((SCREEN_W - 2)) $((SCREEN_H - 2))
}

# click WINDOW X Y: left click at content coordinates.
click() {
    geometry "$1"
    xdotool mousemove --window "$1" $(($2 + ext_l)) $(($3 + ext_t))
    sleep 0.2
    xdotool click 1
    sleep 0.3
    park_pointer
}

# scroll_down WINDOW X Y STEPS: wheel steps with the pointer at X Y.
scroll_down() {
    geometry "$1"
    xdotool mousemove --window "$1" $(($2 + ext_l)) $(($3 + ext_t))
    sleep 0.2
    xdotool click --repeat "$4" --delay 120 5
    sleep 0.3
    park_pointer
}

# resize WINDOW W H: content size.
resize() {
    geometry "$1"
    xdotool windowsize "$1" $(($2 + ext_l + ext_r)) $(($3 + ext_t + ext_b))
    sleep 1.5
}

# action NAME [GVARIANT]: an application action over the private bus.
action() {
    gapplication action "$APP_ID" "$@"
}

# shoot WINDOW NAME [retouch]: screenshot of the window content into the
# scratch output directory. Reads the root window of the virtual display.
# "retouch" paints the four corners white (black and its dark anti-aliasing
# fringe, connected to the corner pixel): an undecorated window with rounded
# corners leaves them black on this display.
shoot() {
    assert_virtual_display
    avoid_toast
    park_pointer
    sleep 0.4
    geometry "$1"
    import -window root "$SHOTS_SCRATCH/root.png"
    target=$SHOTS_SCRATCH/out/$2.png
    if [ "${3:-}" = retouch ]; then
        convert "$SHOTS_SCRATCH/root.png" \
            -crop "${gw}x${gh}+${gx}+${gy}" +repage \
            -fuzz 40% -fill white \
            -draw "color 0,0 floodfill" \
            -draw "color $((gw - 1)),0 floodfill" \
            -draw "color 0,$((gh - 1)) floodfill" \
            -draw "color $((gw - 1)),$((gh - 1)) floodfill" \
            -strip -define png:compression-level=9 "$target"
    else
        convert "$SHOTS_SCRATCH/root.png" \
            -crop "${gw}x${gh}+${gx}+${gy}" +repage \
            -strip -define png:compression-level=9 "$target"
    fi
    # Lossless only: the pictures stay pixel-exact.
    if command -v optipng >/dev/null 2>&1; then
        optipng -quiet -o2 "$target"
    fi
    echo "  $2.png  ${gw}x${gh}"
}

# shoot_cleanest WINDOW NAME: for moving pictures. The mock's test clip is a
# three-second loop whose first half second is blurry (the encoder is still
# catching up after the key frame). Take a few candidates across the loop and
# keep the one with the fewest distinct colours, which is a sharp frame.
shoot_cleanest() {
    best=
    best_colours=0
    for i in 1 2 3 4 5 6; do
        shoot "$1" "$2.candidate$i" >/dev/null
        candidate=$SHOTS_SCRATCH/out/$2.candidate$i.png
        colours=$(identify -format '%k' "$candidate")
        if [ -z "$best" ] || [ "$colours" -lt "$best_colours" ]; then
            best=$candidate
            best_colours=$colours
        fi
    done
    mv "$best" "$SHOTS_SCRATCH/out/$2.png"
    rm -f "$SHOTS_SCRATCH/out/$2".candidate*.png
    echo "  $2.png  ${gw}x${gh}"
}

# Close an in-window dialog.
dismiss() {
    xdotool key Escape
    sleep 1
}

# --- Scenes --------------------------------------------------------------------

# The tabs, the dialogs and the phone screen of a phone that is fully set up.
scene_main() {
    launch TETHER_MOCK_QUIET=1
    click "$main" "$TAB_APPS_X" "$TAB_Y"
    sleep 2
    shoot "$main" apps

    click "$main" "$TAB_PHOTOS_X" "$TAB_Y"
    sleep 5 # thumbnails arrive one by one
    shoot "$main" photos

    click "$main" "$TAB_CALLS_X" "$TAB_Y"
    sleep 2
    shoot "$main" calls

    # One upload is running since the start, a file from the phone arrives
    # at 14 s: at 16 s both show a progress bar.
    click "$main" "$TAB_FILES_X" "$TAB_Y"
    until_t 16
    shoot "$main" files

    click "$main" "$TAB_MESSAGES_X" "$TAB_Y"
    sleep 1.5
    click "$main" "$THREAD_X" "$THREAD_Y"
    sleep 3
    shoot "$main" messages

    click "$main" "$TAB_OVERVIEW_X" "$TAB_Y"
    sleep 1.5
    scroll_down "$main" "$CONTENT_X" "$CONTENT_Y" "$WEBCAM_SCROLL"
    sleep 1.5
    click "$main" "$VCAM_SETUP_X" "$VCAM_SETUP_Y"
    sleep 2
    shoot "$main" virtual-camera-dialog
    dismiss

    action preferences
    sleep 2
    shoot "$main" preferences
    dismiss

    action pairing-qr
    sleep 2
    shoot "$main" pairing-qr
    dismiss

    action mirror "('$PHONE_PREFIX', false)"
    mirror=$(wait_window '^Phone screen') || die "the phone screen window did not open"
    sleep 5 # decoder start-up and the first frames
    shoot_cleanest "$mirror" mirror-window
    stop_app
}

# A phone that was just paired: overview with "Phone screen: Not set up",
# then the first page of the set-up wizard.
scene_fresh() {
    launch TETHER_MOCK_QUIET=1 TETHER_MOCK_ENHANCED=not_set_up
    resize "$main" "$WIN_W" "$OVERVIEW_H"
    shoot "$main" overview
    click "$main" "$ENHANCED_SETUP_X" "$ENHANCED_SETUP_Y"
    sleep 1.5
    resize "$main" "$WIN_W" "$WIN_H"
    shoot "$main" enhanced-wizard
    stop_app
}

# The scripted pair request of the mock tablet, 8 s after the start (the
# other scenes switch it off with TETHER_MOCK_QUIET=1).
scene_pair() {
    launch
    until_t 11
    shoot "$main" pairing-code
    stop_app
}

# Webcam group with the virtual camera ready and the switch on.
scene_webcam() {
    launch TETHER_MOCK_QUIET=1 TETHER_MOCK_WEBCAM_SETUP=ready
    click "$main" "$TAB_CALLS_X" "$TAB_Y" # clears the "Missed calls" row
    sleep 1
    click "$main" "$TAB_OVERVIEW_X" "$TAB_Y"
    sleep 1.5
    scroll_down "$main" "$CONTENT_X" "$CONTENT_Y" "$WEBCAM_SCROLL"
    sleep 1.5
    click "$main" "$WEBCAM_SWITCH_X" "$WEBCAM_SWITCH_Y"
    sleep 4
    shoot "$main" webcam
    stop_app
}

# Incoming-call banner, then the in-call window after "Answer on PC".
scene_call() {
    launch TETHER_MOCK_QUIET=1 TETHER_MOCK_FIRST_CALL=6 TETHER_MOCK_BT=connected
    banner=$(wait_window '^Incoming call') || die "no incoming-call banner"
    xdotool windowminimize "$main"
    sleep 2
    shoot "$banner" incoming-call retouch
    click "$banner" "$BANNER_ANSWER_X" "$BANNER_ANSWER_Y"
    call=$(wait_window '^Call with') || die "the in-call window did not open"
    sleep 4
    shoot "$call" in-call
    stop_app
}

inner() {
    trap inner_cleanup EXIT
    trap 'exit 130' INT
    trap 'exit 143' TERM HUP
    assert_virtual_display

    # White behind the rounded window corners; a compositing window manager so
    # windows are placed, focused and drawn the way they are on a desktop.
    xsetroot -solid white
    metacity --composite >"$SHOTS_SCRATCH/wm.log" 2>&1 &
    wm_pid=$!
    sleep 1

    for scene in $SHOTS_SCENES; do
        case $scene in
        main | fresh | pair | webcam | call)
            echo "scene: $scene"
            "scene_$scene"
            sleep 1
            ;;
        *) die "unknown scene: $scene" ;;
        esac
    done
}

if [ "${SHOTS_INNER:-}" = 1 ]; then
    inner
else
    outer
fi
