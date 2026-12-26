# encoding: utf-8
# === MTOOL_RGSS_CHEAT_HOOK_START ===
# Universal RGSS1/2/3 (RMXP / RMVX / VXAce) Live Cheat Hook & External GUI Bridge
# Hotkeys: F5 (+Gold/Lv/Heal), F6 (Toggle NoClip), F7 (Toggle GodMode), F8 (Instant Kill Enemies), F9 (Cycle EXP/Gold Mult 1x->5x->10x)
unless defined?($mtool_rgss_hook_loaded)
  $mtool_rgss_hook_loaded = true
  $mtool_god_mode = false
  $mtool_noclip = false
  $mtool_no_encounter = false
  $mtool_exp_mult = 1.0
  $mtool_gold_mult = 1.0
  $mtool_mult_hooked = false
  $mtool_last_cmd = ""
  $mtool_frame_tick = 0

  Win32_GetAsyncKeyState = Win32API.new("user32", "GetAsyncKeyState", ["i"], "i") rescue nil
  $mtool_key_cooldown = 0

  def mtool_key_triggered?(vk)
    return false unless Win32_GetAsyncKeyState
    return false if $mtool_key_cooldown > 0
    if (Win32_GetAsyncKeyState.call(vk) & 0x8000) != 0
      $mtool_key_cooldown = 15
      return true
    end
    false
  end

  def mtool_replace_file(src, dst)
    File.rename(src, dst)
    true
  rescue Exception
    begin
      File.delete(dst) if File.exist?(dst)
      File.rename(src, dst)
      true
    rescue Exception
      false
    end
  end

  def mtool_party_members
    return [] unless $game_party
    $game_party.respond_to?(:members) ? $game_party.members : ($game_party.respond_to?(:actors) ? $game_party.actors : [])
  end

  def mtool_play_se
    begin
      if defined?(Sound) && Sound.respond_to?(:play_ok)
        Sound.play_ok
      elsif $game_system && $data_system && $data_system.respond_to?(:decision_se)
        $game_system.se_play($data_system.decision_se)
      end
    rescue Exception
    end
  end

  def mtool_ensure_mult_hooks
    return if $mtool_mult_hooked
    return unless defined?(Game_Party) && defined?(Game_Enemy)
    $mtool_mult_hooked = true

    if Game_Party.method_defined?(:gain_gold) && !Game_Party.method_defined?(:mtool_orig_gain_gold)
      Game_Party.class_eval do
        alias mtool_orig_gain_gold gain_gold
        def gain_gold(n)
          if n > 0 && $mtool_gold_mult != 1.0
            n = (n * $mtool_gold_mult).round
          end
          mtool_orig_gain_gold(n)
        end
      end
    end

    if defined?(Game_Troop) && Game_Troop.method_defined?(:exp_total) && !Game_Troop.method_defined?(:mtool_orig_exp_total)
      Game_Troop.class_eval do
        alias mtool_orig_exp_total exp_total
        def exp_total
          val = mtool_orig_exp_total
          ($mtool_exp_mult != 1.0) ? (val * $mtool_exp_mult).round : val
        end
      end
    elsif Game_Enemy.method_defined?(:exp) && !Game_Enemy.method_defined?(:mtool_orig_exp)
      Game_Enemy.class_eval do
        alias mtool_orig_exp exp
        def exp
          val = mtool_orig_exp
          ($mtool_exp_mult != 1.0) ? (val * $mtool_exp_mult).round : val
        end
      end
    end
  end

  def mtool_tick_update
    begin
      mtool_ensure_mult_hooks
      $mtool_key_cooldown -= 1 if $mtool_key_cooldown > 0
      $mtool_frame_tick = ($mtool_frame_tick + 1) % 30

      # F5 (0x74): Gold +100000, Party Lv +5, Full Heal
      if mtool_key_triggered?(0x74) && $game_party
        $game_party.gain_gold(100000) if $game_party.respond_to?(:gain_gold)
        mtool_party_members.each do |a|
          next unless a
          5.times { a.level_up if a.respond_to?(:level_up) }
          a.recover_all if a.respond_to?(:recover_all)
        end
        mtool_play_se
      end

      # F6 (0x75): Toggle Walk Through Walls (No-Clip)
      if mtool_key_triggered?(0x75) && $game_player
        $mtool_noclip = !$mtool_noclip
        $game_player.instance_variable_set(:@through, $mtool_noclip)
        mtool_play_se
      end

      # F7 (0x76): Toggle God Mode (Infinite HP/SP/MP)
      if mtool_key_triggered?(0x76)
        $mtool_god_mode = !$mtool_god_mode
        mtool_play_se
      end

      # F8 (0x77): Instant Kill All Enemies in Battle
      if mtool_key_triggered?(0x77) && $game_troop
        enemies = $game_troop.respond_to?(:members) ? $game_troop.members : ($game_troop.respond_to?(:enemies) ? $game_troop.enemies : [])
        enemies.each do |e|
          next unless e
          e.hp = 0 if e.respond_to?(:hp=)
        end
        mtool_play_se
      end

      # F9 (0x78): Cycle EXP & Gold Multiplier (1x -> 5x -> 10x -> 1x)
      if mtool_key_triggered?(0x78)
        nxt = ($mtool_exp_mult < 4.0) ? 5.0 : (($mtool_exp_mult < 9.0) ? 10.0 : 1.0)
        $mtool_exp_mult = nxt
        $mtool_gold_mult = nxt
        mtool_play_se
      end

      # Enforce God Mode & No-Clip
      if $mtool_god_mode && $game_party
        mtool_party_members.each do |a|
          next unless a
          a.hp = a.maxhp if a.respond_to?(:maxhp) && a.respond_to?(:hp=)
          a.hp = a.mhp if a.respond_to?(:mhp) && a.respond_to?(:hp=)
          a.sp = a.maxsp if a.respond_to?(:maxsp) && a.respond_to?(:sp=)
          a.mp = a.mmp if a.respond_to?(:mmp) && a.respond_to?(:mp=)
        end
      end

      if $mtool_noclip && $game_player
        $game_player.instance_variable_set(:@through, true)
      end

      if $mtool_no_encounter && $game_player
        $game_player.instance_variable_set(:@encounter_count, 9999)
      end

      # Poll immutable per-command queue files every 30 frames
      if $mtool_frame_tick == 0
        cmd_files = Dir.glob(".mtool_rgss_cmd_*.txt").sort
        cmd_files.each do |cmd_path|
          proc_path = cmd_path + ".proc"
          next unless mtool_replace_file(cmd_path, proc_path)
          begin
            lines = File.readlines(proc_path)
            lines.each do |line|
              parts = line.strip.split(":", 3)
              cmd = parts[0]
              if cmd == "GOLD" && $game_party
                $game_party.instance_variable_set(:@gold, parts[1].to_i)
                $mtool_last_cmd = "GOLD=#{parts[1]}"
              elsif cmd == "EXPMULT"
                $mtool_exp_mult = [parts[1].to_f, 0.0].max
                $mtool_last_cmd = "EXPMULT=#{$mtool_exp_mult}x"
              elsif cmd == "GOLDMULT"
                $mtool_gold_mult = [parts[1].to_f, 0.0].max
                $mtool_last_cmd = "GOLDMULT=#{$mtool_gold_mult}x"
              elsif cmd == "GOD"
                $mtool_god_mode = (parts[1] == "1")
                $mtool_last_cmd = "GOD=#{$mtool_god_mode ? 'ON' : 'OFF'}"
              elsif cmd == "NOCLIP"
                $mtool_noclip = (parts[1] == "1")
                $game_player.instance_variable_set(:@through, $mtool_noclip) if $game_player
                $mtool_last_cmd = "NOCLIP=#{$mtool_noclip ? 'ON' : 'OFF'}"
              elsif cmd == "VAR" && $game_variables
                $game_variables[parts[1].to_i] = parts[2].to_i
                $mtool_last_cmd = "VAR##{parts[1]}=#{parts[2]}"
              elsif cmd == "SW" && $game_switches
                $game_switches[parts[1].to_i] = (parts[2] == "1")
                $mtool_last_cmd = "SW##{parts[1]}=#{parts[2] == '1' ? 'ON' : 'OFF'}"
              elsif cmd == "ALLITEMS" && $game_party
                cnt = parts[1].to_i
                [$data_items, $data_weapons, $data_armors].each do |db|
                  next unless db
                  for i in 1...db.size
                    next unless db[i] && db[i].name != ""
                    if $game_party.respond_to?(:gain_item)
                      begin
                        $game_party.gain_item(db[i], cnt)
                      rescue ArgumentError
                        $game_party.gain_item(i, cnt)
                      end
                    end
                  end
                end
                $mtool_last_cmd = "ALLITEMS x#{cnt}"
              elsif cmd == "NOENC"
                $mtool_no_encounter = (parts[1] == "1")
                $mtool_last_cmd = "NOENC=#{$mtool_no_encounter ? 'ON' : 'OFF'}"
              elsif cmd == "HEALALL"
                mtool_party_members.each { |a| a.recover_all if a && a.respond_to?(:recover_all) }
                $mtool_last_cmd = "HEALALL"
              end
            end
            mtool_play_se
          ensure
            File.delete(proc_path) rescue nil
          end
        end

        if $game_party
          gold = $game_party.respond_to?(:gold) ? $game_party.gold : 0
          acts = mtool_party_members
          leader = acts[0]
          lv = leader ? leader.level : 0
          hp = leader ? leader.hp : 0
          mhp = leader ? (leader.respond_to?(:mhp) ? leader.mhp : (leader.respond_to?(:maxhp) ? leader.maxhp : 0)) : 0
          map_id = $game_map ? $game_map.map_id : 0
          safe_cmd = $mtool_last_cmd.to_s.gsub("\\", "\\\\").gsub("\"", "\\\"")
          File.open(".mtool_rgss_state.json.tmp", "w") do |f|
            f.write("{\"engine\":\"RGSS\",\"gold\":#{gold},\"mapId\":#{map_id},\"leaderLv\":#{lv},\"leaderHp\":#{hp},\"leaderMhp\":#{mhp},\"godMode\":#{$mtool_god_mode},\"noClip\":#{$mtool_noclip},\"noEncounter\":#{$mtool_no_encounter},\"expMult\":#{$mtool_exp_mult},\"goldMult\":#{$mtool_gold_mult},\"lastCmd\":\"#{safe_cmd}\"}")
          end
          mtool_replace_file(".mtool_rgss_state.json.tmp", ".mtool_rgss_state.json")
        end
      end
    rescue Exception
    end
  end

  module Graphics
    class << self
      unless method_defined?(:mtool_orig_update)
        alias mtool_orig_update update
        def update
          mtool_orig_update
          mtool_tick_update
        end
      end
    end
  end
end
# === MTOOL_RGSS_CHEAT_HOOK_END ===
