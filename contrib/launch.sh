# Shared launch steps for the `nucleon` command. Installed to ~/.local/lib/nucleon.
# `nucleon update` replaces this file. Put personal settings in ~/.config/nucleon/env.

# Source legacy ~/.config/nucleonic/env first if present, then ~/.config/nucleon/env.
if [ -r "$HOME/.config/nucleonic/env" ]; then
  set -a
  . "$HOME/.config/nucleonic/env"
  set +a
fi
if [ -r "$HOME/.config/nucleon/env" ]; then
  set -a
  . "$HOME/.config/nucleon/env"
  set +a
fi

# Mirror legacy NUCLEONIC_* env vars into NUCLEON_* so existing configs keep working.
: "${NUCLEON_CUSTOM_ICONS:=${NUCLEONIC_CUSTOM_ICONS:-}}"
: "${NUCLEON_USAGE_COLORS:=${NUCLEONIC_USAGE_COLORS:-}}"
: "${NUCLEON_USAGE_PROVIDERS:=${NUCLEONIC_USAGE_PROVIDERS:-}}"
: "${NUCLEON_USAGE_COMMAND:=${NUCLEONIC_USAGE_COMMAND:-}}"
: "${NUCLEON_KEEP_ITERM_PROFILE:=${NUCLEONIC_KEEP_ITERM_PROFILE:-}}"
: "${NUCLEON_AGENT_FIRST_SIDEBAR:=${NUCLEONIC_AGENT_FIRST_SIDEBAR:-1}}"
case "${NUCLEON_USAGE_COMMAND:-}" in
  "$HOME/.local/bin/nucleonic-usage")
    [ -x "$HOME/.local/bin/nucleon-usage" ] && NUCLEON_USAGE_COMMAND="$HOME/.local/bin/nucleon-usage"
    ;;
esac
[ -n "${NUCLEON_CUSTOM_ICONS:-}" ] && export NUCLEON_CUSTOM_ICONS NUCLEONIC_CUSTOM_ICONS="$NUCLEON_CUSTOM_ICONS"
[ -n "${NUCLEON_USAGE_COLORS:-}" ] && export NUCLEON_USAGE_COLORS NUCLEONIC_USAGE_COLORS="$NUCLEON_USAGE_COLORS"
[ -n "${NUCLEON_USAGE_PROVIDERS:-}" ] && export NUCLEON_USAGE_PROVIDERS
[ -n "${NUCLEON_USAGE_COMMAND:-}" ] && export NUCLEON_USAGE_COMMAND
[ -n "${NUCLEON_KEEP_ITERM_PROFILE:-}" ] && export NUCLEON_KEEP_ITERM_PROFILE
[ -n "${NUCLEON_AGENT_FIRST_SIDEBAR:-}" ] && export NUCLEON_AGENT_FIRST_SIDEBAR

# Show provider logos only where the terminal maps them to the Nucleonic Icons font.
# Other terminals show plain symbols, never empty boxes.
if [ -z "${NUCLEON_CUSTOM_ICONS:-}${NUCLEONIC_CUSTOM_ICONS:-}" ]; then
  case "${TERM_PROGRAM:-}" in
    iTerm.app)
      if [ "${ITERM_PROFILE:-}" = "Nucleon" ] || [ "${ITERM_PROFILE:-}" = "Nucleonic" ]; then
        export NUCLEON_CUSTOM_ICONS=1
      fi
      ;;
    ghostty)
      if grep -qs '^[[:space:]]*font-codepoint-map.*U+F5002' \
        "${XDG_CONFIG_HOME:-$HOME/.config}/ghostty/config" \
        "${XDG_CONFIG_HOME:-$HOME/.config}/ghostty/config.ghostty" \
        "$HOME/Library/Application Support/com.mitchellh.ghostty/config" \
        "$HOME/Library/Application Support/com.mitchellh.ghostty/config.ghostty"; then
        export NUCLEON_CUSTOM_ICONS=1
      fi
      ;;
  esac
fi

if [ -n "${NUCLEON_USAGE_PROVIDERS:-}" ] && [ -z "${NUCLEON_USAGE_COMMAND:-}" ] &&
  [ -x "$HOME/.local/bin/nucleon-usage" ]; then
  export NUCLEON_USAGE_COMMAND="$HOME/.local/bin/nucleon-usage"
fi

# iTerm: use the Nucleon profile (logos, Cmd and Option shortcuts) while the interface is
# open, then return the tab to its own profile. NUCLEON_KEEP_ITERM_PROFILE=1 turns this off.
if [ "$#" -eq 0 ] && [ "${TERM_PROGRAM:-}" = iTerm.app ] && [ -t 1 ] &&
  [ "${ITERM_PROFILE:-Nucleon}" != Nucleon ] && [ "${ITERM_PROFILE:-Nucleon}" != Nucleonic ] &&
  [ -z "${NUCLEON_KEEP_ITERM_PROFILE:-}${HERDR_ENV:-}${SSH_CONNECTION:-}" ] &&
  [ -r "$HOME/Library/Application Support/iTerm2/DynamicProfiles/nucleon.json" ]; then
  case "$(defaults read com.googlecode.iterm2 PreventEscapeSequenceFromChangingProfile 2>/dev/null)" in
    0)
      nucleon_profile=$ITERM_PROFILE
      nucleon_status=0
      printf '\033]1337;SetProfile=Nucleon\007'
      ITERM_PROFILE=Nucleon "$0" || nucleon_status=$?
      printf '\033]1337;SetProfile=\007\033]1337;SetProfile=%s\007' "$nucleon_profile"
      exit "$nucleon_status"
      ;;
    1) ;;
    *) printf '\033]1337;SetProfile=Nucleon\007' ;;
  esac
fi

# Live titles: starts one background copy, and only when the interface opens.
if [ "$#" -eq 0 ] && [ -x "$HOME/.local/bin/nucleon-titles" ]; then
  "$HOME/.local/bin/nucleon-titles" --ensure >/dev/null 2>&1 || true
fi
