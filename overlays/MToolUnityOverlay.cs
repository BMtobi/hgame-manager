// MTool Unity Mono Live Overlay (BepInEx 5 Plugin)
//
// Build (against target game's BepInEx/core/BepInEx.dll & UnityEngine modules):
//   csc /target:library /out:MToolUnityOverlay.dll /r:BepInEx.dll /r:UnityEngine.dll /r:UnityEngine.CoreModule.dll /r:UnityEngine.IMGUIModule.dll /r:UnityEngine.InputLegacyModule.dll MToolUnityOverlay.cs
//
// Features:
// - F10 or Ctrl+M toggles compact in-game overlay
// - Time.timeScale speedhack (0.5x / 1x / 2x / 3x / 5x) without unpausing paused menus
// - PlayerPrefs.Save() trigger
// - Atomic file bridge (.mtool_live_state.json / .mtool_live_cmd_*.json)

using System;
using System.IO;
using System.Text;
using BepInEx;
using UnityEngine;
using UnityEngine.SceneManagement;

namespace MToolUnityOverlay
{
    [BepInPlugin("com.mtool.unity.overlay", "MTool Unity Overlay", "1.0.0")]
    public class MToolUnityOverlayPlugin : BaseUnityPlugin
    {
        private static readonly float[] Speeds = { 0.5f, 1.0f, 2.0f, 3.0f, 5.0f };
        private static readonly string[] SpeedLabels = { "0.5x", "1x", "2x", "3x", "5x" };

        private bool _showUi = false;
        private bool _legacyInputBroken = false;
        private float _targetSpeed = 1.0f;
        private float _nextCmdPoll = 0f;
        private float _nextStateWrite = 0f;
        private string _gameRoot = "";
        private string _stateFile = "";
        private string _stateTmpFile = "";
        private Rect _winRect = new Rect(24, 24, 290, 210);

        private void Awake()
        {
            _gameRoot = Path.GetFullPath(Path.Combine(Application.dataPath, ".."));
            _stateFile = Path.Combine(_gameRoot, ".mtool_live_state.json");
            _stateTmpFile = Path.Combine(_gameRoot, ".mtool_live_state.json.tmp");
        }

        private void Update()
        {
            if (!_legacyInputBroken)
            {
                try
                {
                    if (Input.GetKeyDown(KeyCode.F10) ||
                        ((Input.GetKey(KeyCode.LeftControl) || Input.GetKey(KeyCode.RightControl)) && Input.GetKeyDown(KeyCode.M)))
                    {
                        _showUi = !_showUi;
                    }
                }
                catch (InvalidOperationException)
                {
                    // Game uses Unity New Input System exclusively; remote bridge toggle_ui still works.
                    _legacyInputBroken = true;
                }
            }

            if (Mathf.Abs(_targetSpeed - 1.0f) > 0.01f && Time.timeScale > 0.0f && Mathf.Abs(Time.timeScale - _targetSpeed) > 0.01f)
            {
                Time.timeScale = _targetSpeed;
            }

            float now = Time.unscaledTime;
            if (now >= _nextCmdPoll)
            {
                _nextCmdPoll = now + 0.5f;
                PollBridgeCommands();
            }
            if (now >= _nextStateWrite)
            {
                _nextStateWrite = now + 1.2f;
                WriteBridgeState();
            }
        }

        private void PollBridgeCommands()
        {
            try
            {
                string[] files = Directory.GetFiles(_gameRoot, ".mtool_live_cmd_*.json");
                Array.Sort(files, StringComparer.Ordinal);
                foreach (string f in files)
                {
                    string txt = File.ReadAllText(f);
                    File.Delete(f);
                    ApplyJsonCommand(txt);
                }
            }
            catch
            {
                // Ignore transient file locks
            }
        }

        private void ApplySpeed(float val)
        {
            if (val < 0.1f || val > 10.0f) return;
            _targetSpeed = val;
            if (Time.timeScale > 0.0f)
            {
                Time.timeScale = val;
            }
        }

        private void ApplyJsonCommand(string json)
        {
            if (string.IsNullOrEmpty(json)) return;
            if (json.Contains("\"set_speed\""))
            {
                ApplySpeed(ExtractJsonFloat(json, "value", 1.0f));
            }
            else if (json.Contains("\"save_prefs\""))
            {
                PlayerPrefs.Save();
            }
            else if (json.Contains("\"toggle_ui\""))
            {
                _showUi = !_showUi;
            }
        }

        private static float ExtractJsonFloat(string json, string key, float fallback)
        {
            string token = "\"" + key + "\"";
            int idx = json.IndexOf(token, StringComparison.Ordinal);
            if (idx < 0) return fallback;
            int colon = json.IndexOf(':', idx + token.Length);
            if (colon < 0) return fallback;
            int i = colon + 1;
            while (i < json.Length && (json[i] == ' ' || json[i] == '\t' || json[i] == '"')) i++;
            int start = i;
            while (i < json.Length && (char.IsDigit(json[i]) || json[i] == '.' || json[i] == '-')) i++;
            float parsed;
            if (float.TryParse(json.Substring(start, i - start), System.Globalization.NumberStyles.Float, System.Globalization.CultureInfo.InvariantCulture, out parsed))
                return parsed;
            return fallback;
        }

        private static string EscapeJsonString(string s)
        {
            if (string.IsNullOrEmpty(s)) return "";
            var sb = new StringBuilder(s.Length + 8);
            for (int i = 0; i < s.Length; i++)
            {
                char c = s[i];
                if (c == '\\') sb.Append("\\\\");
                else if (c == '"') sb.Append("\\\"");
                else if (c == '\n') sb.Append("\\n");
                else if (c == '\r') sb.Append("\\r");
                else if (c == '\t') sb.Append("\\t");
                else if (c >= 0x20) sb.Append(c);
            }
            return sb.ToString();
        }

        private void WriteBridgeState()
        {
            try
            {
                string sceneName = EscapeJsonString(SceneManager.GetActiveScene().name ?? "");
                string payload = string.Format(
                    System.Globalization.CultureInfo.InvariantCulture,
                    "{{\"speed_mult\":{0:0.##},\"scene\":\"{1}\"}}",
                    _targetSpeed,
                    sceneName
                );
                File.WriteAllText(_stateTmpFile, payload);
                if (File.Exists(_stateFile))
                {
                    File.Replace(_stateTmpFile, _stateFile, null);
                }
                else
                {
                    File.Move(_stateTmpFile, _stateFile);
                }
            }
            catch
            {
                // Ignore transient I/O errors
            }
        }

        private void OnGUI()
        {
            if (!_showUi) return;
            _winRect = GUI.Window(77241, _winRect, DrawWindow, "MTool Unity (F10)");
        }

        private void DrawWindow(int id)
        {
            GUILayout.Label("Scene: " + SceneManager.GetActiveScene().name);
            GUILayout.Label(string.Format("Speed: {0:0.##}x (Time.timeScale={1:0.##})", _targetSpeed, Time.timeScale));

            GUILayout.BeginHorizontal();
            for (int i = 0; i < Speeds.Length; i++)
            {
                if (GUILayout.Button(SpeedLabels[i]))
                {
                    ApplySpeed(Speeds[i]);
                }
            }
            GUILayout.EndHorizontal();

            GUILayout.Space(8);
            if (GUILayout.Button("Save PlayerPrefs"))
            {
                PlayerPrefs.Save();
            }
            if (GUILayout.Button("Close (F10)"))
            {
                _showUi = false;
            }
            GUI.DragWindow();
        }
    }
}
