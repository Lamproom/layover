# fish completion for layover
set -l cmds daemon bar toggle show menu status now stop lock dark hold next release warm brightness check doctor hacks rotation audition saver wear thumbs sync-greeter
function __layover_hacks
    layover hacks 2>/dev/null | cut -c4- | cut -d' ' -f1
end
complete -c layover -f
complete -c layover -n "not __fish_seen_subcommand_from $cmds" -a daemon -d "run the idle line"
complete -c layover -n "not __fish_seen_subcommand_from $cmds" -a bar -d "the waybar module"
complete -c layover -n "not __fish_seen_subcommand_from $cmds" -a toggle -d "open or close the drawer"
complete -c layover -n "not __fish_seen_subcommand_from $cmds" -a show -d "open the drawer"
complete -c layover -n "not __fish_seen_subcommand_from $cmds" -a menu -d "the quick menu"
complete -c layover -n "not __fish_seen_subcommand_from $cmds" -a status -d "what the idle line is doing, and why"
complete -c layover -n "not __fish_seen_subcommand_from $cmds" -a now -d "start the saver now"
complete -c layover -n "not __fish_seen_subcommand_from $cmds" -a stop -d "stop the saver"
complete -c layover -n "not __fish_seen_subcommand_from $cmds" -a lock -d "lock the session now"
complete -c layover -n "not __fish_seen_subcommand_from $cmds" -a dark -d "darken the screens until the next input"
complete -c layover -n "not __fish_seen_subcommand_from $cmds" -a hold -d "hold the saver, the lock and the dark"
complete -c layover -n "not __fish_seen_subcommand_from $cmds" -a next -d "start the next run with a hack, or skip one"
complete -c layover -n "not __fish_seen_subcommand_from $cmds" -a release -d "end a hold"
complete -c layover -n "not __fish_seen_subcommand_from $cmds" -a warm -d "the night light: off until morning, or on"
complete -c layover -n "not __fish_seen_subcommand_from $cmds" -a brightness -d "the monitors' brightness: read it, hold it, or follow the hour"
complete -c layover -n "not __fish_seen_subcommand_from $cmds" -a check -d "check the config"
complete -c layover -n "not __fish_seen_subcommand_from $cmds" -a doctor -d "check the setup"
complete -c layover -n "not __fish_seen_subcommand_from $cmds" -a hacks -d "list the hacks"
complete -c layover -n "not __fish_seen_subcommand_from $cmds" -a rotation -d "how often a hack comes up"
complete -c layover -n "not __fish_seen_subcommand_from $cmds" -a audition -d "step through every hack"
complete -c layover -n "not __fish_seen_subcommand_from $cmds" -a saver -d "show hacks now, without the daemon"
complete -c layover -n "not __fish_seen_subcommand_from $cmds" -a wear -d "run the wear test"
complete -c layover -n "not __fish_seen_subcommand_from $cmds" -a thumbs -d "draw the drawer's thumbnails"
complete -c layover -n "not __fish_seen_subcommand_from $cmds" -a sync-greeter -d "write the greeter's copy of theme and settings"
complete -c layover -n "__fish_seen_subcommand_from status doctor" -l json -d 'JSON'
complete -c layover -n "__fish_seen_subcommand_from toggle show menu" -l center -d 'open at the middle of the bar'
complete -c layover -n "__fish_seen_subcommand_from dark" -l delay -xa '600ms 1s' -d 'wait first'
complete -c layover -n "__fish_seen_subcommand_from hold" -a '30m 1h 2h 4h +15m -15m'
complete -c layover -n "__fish_seen_subcommand_from warm" -a 'off on'
complete -c layover -n "__fish_seen_subcommand_from brightness" -a 'get auto 25 50 75 100'
complete -c layover -n "__fish_seen_subcommand_from brightness" -l until-morning -d 'hold it until morning'
complete -c layover -n "__fish_seen_subcommand_from next rotation wear thumbs" -a '(__layover_hacks)'
complete -c layover -n "__fish_seen_subcommand_from rotation" -a 'never sometimes often'
complete -c layover -n "__fish_seen_subcommand_from audition" -l from -xa '(__layover_hacks)' -d 'start with this hack'
complete -c layover -n "__fish_seen_subcommand_from saver" -l hack -xa '(__layover_hacks)' -d 'show this hack'
complete -c layover -n "__fish_seen_subcommand_from saver" -l for -x -d 'how long'
complete -c layover -n "__fish_seen_subcommand_from saver" -l window -x -d 'in a window of this size'
complete -c layover -n "__fish_seen_subcommand_from saver" -l shots -rF -d 'write pictures here'
complete -c layover -n "__fish_seen_subcommand_from wear" -l minutes -x -d 'how long'
complete -c layover -n "__fish_seen_subcommand_from wear" -l out -rF -d 'heat maps go here'
complete -c layover -n "__fish_seen_subcommand_from wear" -l canvas -x -d 'one output of this size'
complete -c layover -n "__fish_seen_subcommand_from thumbs" -l force -d 'draw every one'
complete -c layover -n "__fish_seen_subcommand_from thumbs" -l gentle -d 'pause between'
