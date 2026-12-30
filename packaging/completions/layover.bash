# bash completion for layover
_layover() {
  local cur prev words=""
  cur="${COMP_WORDS[COMP_CWORD]}"
  prev="${COMP_WORDS[COMP_CWORD-1]}"
  _layover_hacks() { layover hacks 2>/dev/null | cut -c4- | cut -d' ' -f1; }
  if [[ $COMP_CWORD -eq 1 ]]; then
    words="daemon bar toggle show menu status now stop lock dark hold next release warm brightness check doctor hacks rotation audition saver wear thumbs sync-greeter help --version"
  else
    case "${COMP_WORDS[1]}" in
      status|doctor) words="--json" ;;
      toggle|show|menu) words="--center" ;;
      dark) if [[ $prev == --delay ]]; then words="600ms 1s"; else words="--delay"; fi ;;
      hold) words="30m 1h 2h 4h +15m -15m" ;;
      warm) words="off on" ;;
      brightness) if [[ $COMP_CWORD -eq 2 ]]; then words="get auto 25 50 75 100"; else words="--until-morning"; fi ;;
      next) words="$(_layover_hacks)" ;;
      rotation)
        if [[ $COMP_CWORD -eq 2 ]]; then words="$(_layover_hacks)"; else words="never sometimes often"; fi ;;
      audition) if [[ $prev == --from ]]; then words="$(_layover_hacks)"; else words="--from"; fi ;;
      saver) if [[ $prev == --hack ]]; then words="$(_layover_hacks)"; else words="--hack --for --window --shots"; fi ;;
      wear) words="--minutes --out --canvas $(_layover_hacks)" ;;
      thumbs) words="--force --gentle $(_layover_hacks)" ;;
    esac
  fi
  COMPREPLY=($(compgen -W "$words" -- "$cur"))
}
complete -F _layover layover
