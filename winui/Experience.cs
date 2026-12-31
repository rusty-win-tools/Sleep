using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Media;
using System.Text.Json;
using Windows.ApplicationModel.DataTransfer;
using Windows.System;

namespace RustyPreview;

public sealed partial class MainWindow
{
    private JsonElement _sleep;
    private JsonElement[] _sessions = [], _sources = [], _checks = [];
    private int? _focusSession, _focusSource, _limitSource;
    private int _version;
    private readonly Dictionary<int, TextBox> _search = [];

    private static StackPanel Stack(params UIElement[] children)
    {
        var box = new StackPanel { Spacing = 10 };
        foreach (var child in children) box.Children.Add(child);
        return box;
    }

    private static StackPanel Line(params UIElement[] children)
    {
        var panel = Stack(children);
        panel.Orientation = Orientation.Horizontal;
        return panel;
    }

    private static Grid Columns(params FrameworkElement[] items)
    {
        var grid = new Grid { ColumnSpacing = 12 };
        foreach (var item in items)
        {
            Grid.SetColumn(item, grid.ColumnDefinitions.Count);
            grid.ColumnDefinitions.Add(new ColumnDefinition());
            grid.Children.Add(item);
        }
        return grid;
    }

    private static Grid Panel(FrameworkElement header, FrameworkElement body)
    {
        var grid = new Grid { RowSpacing = 12 };
        grid.RowDefinitions.Add(new RowDefinition { Height = GridLength.Auto });
        grid.RowDefinitions.Add(new RowDefinition());
        Grid.SetRow(body, 1);
        grid.Children.Add(header);
        grid.Children.Add(body);
        return grid;
    }

    private static ComboBox Choose(string label, params string[] choices) => new()
    {
        Header = label, ItemsSource = choices, SelectedIndex = 0, HorizontalAlignment = HorizontalAlignment.Stretch
    };

    private static ComboBox Modes() => Choose("Mode", "All", "Sleep", "Hibernate", "Modern Standby", "Unspecified");
    private static TextBlock Body(string text) => new() { Text = text, TextWrapping = TextWrapping.Wrap, IsTextSelectionEnabled = true };
    private static string Known(JsonElement value) => value.ValueKind == JsonValueKind.Null ? "Unknown" : value.ToString();
    private static long? Seconds(JsonElement item) => item.GetProperty("seconds").ValueKind == JsonValueKind.Number ? item.GetProperty("seconds").GetInt64() : null;
    private static string Elapsed(long? seconds) => seconds is long n ? $"{n / 3600}h {n / 60 % 60:D2}m {n % 60:D2}s" : "Unknown";
    private static string LabelFor(JsonElement s) => $"{s.GetProperty("time")}    •    {s.GetProperty("mode")}    •    {Elapsed(Seconds(s))}";

    private Task Inspect(int id)
    {
        _limitSource = null;
        _focusSession = id;
        GoTo(2);
        return Task.CompletedTask;
    }

    private Task SourceHistory(int source)
    {
        _limitSource = source;
        _focusSession = _sources[source].GetProperty("ids")[0].GetInt32();
        GoTo(2);
        return Task.CompletedTask;
    }

    private void BuildPages()
    {
        var report = Stack(Card(Stack(Heading("Why is this PC awake?"),
            Body("Run five read-only powercfg checks and look for sleep and wake evidence among up to 3,000 recent System events. Capture while the problem is happening."),
            Body("Open or drop one Sleep JSON or System event XML from one PC (24 MiB maximum). No elevation, background monitoring or power-setting changes."))));
        var status = Body("No report loaded.");
        var progress = new ProgressBar { IsIndeterminate = true, Visibility = Visibility.Collapsed };
        var commands = Line();
        bool unsaved = false, stopping = false;
        var cancel = ActionButton("Cancel scan", async () =>
        {
            if (stopping) return;
            stopping = true;
            status.Text = "Stopping power checks…";
            await CallAsync(new { op = "cancel" });
        });
        cancel.Visibility = Visibility.Collapsed;
        var history = ActionButton("Save history…", () => Busy(() => Export(false)));
        var full = ActionButton("Save full report…", () => Busy(() => Export(true)));
        history.Visibility = full.Visibility = Visibility.Collapsed;
        commands.Children.Add(ActionButton("Scan this PC", () => Busy(() => Load(true)), true));
        commands.Children.Add(ActionButton("Open…", () => Busy(() => Load(false))));
        commands.Children.Add(history);
        commands.Children.Add(full);
        Task<bool> Discard() => ConfirmAsync("Discard the latest scan?",
            "A history-only export excludes power checks. Save a full report if you need the original check responses.", "Discard");
        CanClosePreviewAsync = async () =>
        {
            bool busy = progress.Visibility == Visibility.Visible;
            if (busy) Notify(cancel.Visibility == Visibility.Visible ? "Cancel the scan on Overview, or wait for the checks to finish." : "Wait for the report operation to finish before closing.");
            return !busy && (!unsaved || await Discard());
        };
        ReceivePathsAsync = inputs => Busy(() => Load(false, inputs));
        async Task Busy(Func<Task> action)
        {
            if (progress.Visibility == Visibility.Visible) throw new InvalidOperationException("Wait for the current report operation.");
            progress.Visibility = Visibility.Visible;
            commands.Visibility = Visibility.Collapsed;
            try { await action(); }
            finally
            {
                progress.Visibility = Visibility.Collapsed;
                commands.Visibility = Visibility.Visible;
            }
        }
        async Task Load(bool local, string[]? inputs = null)
        {
            if (!local && inputs is null)
            {
                if (await OpenFileAsync(".xml", ".json") is not string path) return;
                inputs = [path];
            }
            if (unsaved && !await Discard()) return;
            var previous = status.Text;
            if (local) GoTo(0);
            status.Text = local ? "Checking requests, wake evidence, timers, devices, sleep states and System events…" : "Correlating transitions…";
            try
            {
                var response = await CallAsync(new { op = local ? "scan" : "open", inputs });
                while (response.TryGetProperty("phase", out var phase))
                {
                    cancel.Visibility = Visibility.Visible;
                    if (!stopping) status.Text = phase.ToString();
                    await Task.Delay(250);
                    response = await CallAsync(new { op = "progress" });
                }
                if (response.TryGetProperty("cancelled", out _))
                {
                    status.Text = previous;
                    Notify("Scan cancelled. The previous report is unchanged.");
                    return;
                }
                _sleep = response;
                unsaved = local;
                _version++;
                _sessions = _sleep.GetProperty("sessions").EnumerateArray().ToArray();
                _sources = _sleep.GetProperty("sources").EnumerateArray().ToArray();
                _checks = _sleep.GetProperty("checks").EnumerateArray().ToArray();
                _focusSession = _focusSource = _limitSource = null;
                string when = _sleep.GetProperty("captured").GetString() is string capture ? $"   •   Captured {capture}" : "";
                status.Text = $"{(local ? "This PC" : Path.GetFileName(inputs?.FirstOrDefault()))}{when}   •   {_sleep.GetProperty("records")} events   •   UTC";
                history.Visibility = ShowIf(_sleep.GetProperty("records").GetInt32() > 0);
                full.Visibility = ShowIf(_checks.Any(c => c.GetProperty("at").ValueKind != JsonValueKind.Null));
                Overview(report);
                GoTo(0);
            }
            catch { status.Text = previous; throw; }
            finally { cancel.Visibility = Visibility.Collapsed; stopping = false; }
        }
        async Task Export(bool power)
        {
            if (!power && (_version == 0 || _sleep.GetProperty("records").GetInt32() == 0))
            {
                Notify("Load a report with event history first.");
                return;
            }
            if (power && !await ConfirmAsync("Include the original power checks?",
                "This adds Windows responses that may identify local paths, accounts, devices and scheduled tasks. Keep this file private.", "Include power checks")) return;
            string? path = await SaveFileAsync(power ? "Sleep-full" : "Sleep-history", ".json");
            if (path == null) return;
            bool replace = File.Exists(path);
            if (replace && new FileInfo(path).Length > 0 && !await ConfirmAsync("Replace report?", $"Overwrite {path}?", "Replace")) return;
            await CallAsync(new { op = "export", path, power, confirmed = power, replace });
            if (power) unsaved = false;
            Notify($"Saved {Path.GetFileName(path)}. Event history includes timestamps, source labels and timer owners.", InfoBarSeverity.Success);
        }
        AddPage("Overview", "\uE708", new ScrollViewer { Content = Stack(status, progress, cancel, report) }, commands: commands);
        AddChecks();
        AddHistory();
        AddSources();
        var coverage = Body("");
        AddPage("Guide", "\uE946", new ScrollViewer { Content = Stack(
            Card(Stack(Heading("Evidence coverage"), coverage)),
            Card(Stack(Heading("How transitions match"), Body("Power-Troubleshooter event 1 provides explicit endpoints. Nearby Kernel-Power 42 and 107 events add context. Standalone 42/107 and Modern Standby 506/507 pairs are estimates and do not cross known restart boundaries. Incomplete endpoints remain visible."))),
            Card(Stack(Heading("Investigate unexpected wakes"), Body("Check requests during the problem. A display request need not prevent idle sleep. Compare the most recent wake with the event source and timer owner. A current request or armed device cannot fill in missing history."))),
            Card(Stack(Heading("Keep reports private"), Body("One XML document or Sleep JSON from one PC, up to 24 MiB and 5,000 matching events. History includes dates, source labels and timer owners. Full reports also include original responses that can identify local accounts, paths and devices."))),
            Caption("F5 or Ctrl+R scan   •   Ctrl+O open   •   Ctrl+E save history   •   Ctrl+F search   •   Ctrl+1–5 switch views")) }, () =>
        {
            coverage.Text = _version == 0 ? "Scan or import to check which sources were available." :
                $"{_sleep.GetProperty("records")} events   •   {_sleep.GetProperty("skipped")} skipped or duplicate   •   {_checks.Count(c => c.GetProperty("success").ValueKind == JsonValueKind.True)} successful checks" +
                (_sleep.GetProperty("limited").GetBoolean() ? "\nThe 3,000-event query limit was reached. Earlier endpoints may be missing." : "") +
                (_sleep.GetProperty("log_error").GetString() is string error ? $"\nSystem log unavailable: {error}" : "");
            return Task.CompletedTask;
        });
        async void ReadPc() => await GuardAsync(() => Busy(() => Load(true)));
        AddAccelerator(VirtualKey.F5, VirtualKeyModifiers.None, ReadPc);
        AddAccelerator(VirtualKey.R, VirtualKeyModifiers.Control, ReadPc);
        AddAccelerator(VirtualKey.O, VirtualKeyModifiers.Control, async () => await GuardAsync(() => Busy(() => Load(false))));
        AddAccelerator(VirtualKey.E, VirtualKeyModifiers.Control, async () => await GuardAsync(() => Busy(() => Export(false))));
        AddAccelerator(VirtualKey.F, VirtualKeyModifiers.Control, () =>
        {
            if (!_search.ContainsKey(hostIndex)) GoTo(2);
            var box = _search[hostIndex];
            box.Focus(FocusState.Keyboard);
            box.SelectAll();
        });
        Root.AllowDrop = true;
        Root.DragOver += (_, args) =>
        {
            if (progress.Visibility != Visibility.Visible && args.DataView.Contains(StandardDataFormats.StorageItems))
                args.AcceptedOperation = DataPackageOperation.Copy;
        };
        Root.Drop += async (_, args) =>
        {
            if (!args.DataView.Contains(StandardDataFormats.StorageItems)) return;
            var deferral = args.GetDeferral();
            try
            {
                await GuardAsync(async () =>
                {
                    var items = await args.DataView.GetStorageItemsAsync();
                    await Busy(() => Load(false, items.Select(item => item.Path).ToArray()));
                });
            }
            finally { deferral.Complete(); }
        };
    }

    private StackPanel CrossCheck()
    {
        var panel = Stack(Heading("Last wake and event history"));
        var check = _sleep.GetProperty("cross");
        if (check.ValueKind == JsonValueKind.Null)
        {
            panel.Children.Add(Body("No successful last-wake reading. History uses only recorded source text."));
            return panel;
        }
        panel.Children.Add(Body($"Query: {Known(check.GetProperty("source"))}\n{check.GetProperty("label")}"));
        if (check.GetProperty("session").ValueKind == JsonValueKind.Number)
        {
            int i = check.GetProperty("session").GetInt32();
            var session = _sessions[i];
            panel.Children.Add(Body($"Event: {session.GetProperty("end")} UTC    •    {session.GetProperty("source")}"));
            panel.Children.Add(ActionButton("Inspect recorded wake", () => Inspect(i)));
        }
        return panel;
    }

    private void Overview(StackPanel report)
    {
        report.Children.Clear();
        Border Tile(string title, string key, string hint) => Card(Stack(Caption(title), Heading(Known(_sleep.GetProperty(key))), Body(hint)));
        report.Children.Add(Columns(Tile("Active requests", "requests", "At check time only"),
            Tile("Timed transitions", "timed", "Explicit and estimated"), Tile("Unattributed wakes", "missing_wakes", "Wake time, no source")));
        var coverage = Stack(Heading("Coverage"));
        int failed = _checks.Count(c => c.GetProperty("success").ValueKind == JsonValueKind.False);
        int missing = _checks.Count(c => c.GetProperty("success").ValueKind == JsonValueKind.Null);
        coverage.Children.Add(Body($"Power checks: {5 - failed - missing} successful, {failed} unavailable, {missing} not captured.   •   Skipped events: {_sleep.GetProperty("skipped")}"));
        if (_sleep.GetProperty("log_error").GetString() is string error) coverage.Children.Add(Body($"System log unavailable: {error}"));
        if (_sleep.GetProperty("limited").GetBoolean()) coverage.Children.Add(Body("The live query reached its event limit. Older transitions may be missing."));
        coverage.Children.Add(Line(ActionButton("Power checks", () => { GoTo(1); return Task.CompletedTask; }),
            ActionButton("Review history", () => { GoTo(2); return Task.CompletedTask; }),
            ActionButton("Wake sources", () => { GoTo(3); return Task.CompletedTask; })));
        report.Children.Add(Card(coverage));
        report.Children.Add(Card(CrossCheck()));
        var mode = Modes();
        var chart = new Grid { Height = 84, ColumnSpacing = 4 };
        var info = Body("");
        void Draw()
        {
            chart.Children.Clear();
            chart.ColumnDefinitions.Clear();
            var items = _sessions.Where(s => mode.SelectedIndex == 0 || s.GetProperty("mode").ToString() == mode.SelectedItem?.ToString()).TakeLast(30).ToArray();
            var seconds = items.Select(Seconds).OfType<long>().Order().ToArray();
            int n = seconds.Length;
            long? median = n == 0 ? null : (seconds[(n - 1) / 2] + seconds[n / 2]) / 2;
            info.Text = items.Length == 0 ? "No transitions match this mode." :
                $"{n} timed   •   Median {Elapsed(median)}   •   {seconds.Count(v => v < 300)} under five minutes. Select a column to inspect.";
            foreach (var item in items)
            {
                long? value = Seconds(item);
                var bar = new Border
                {
                    Height = Math.Max(1, 80.0 * (value ?? 0) / Math.Max(1L, seconds.LastOrDefault())),
                    Opacity = value == null ? .2 : item.GetProperty("explicit").GetBoolean() ? 1 : .55,
                    Background = (Brush)Application.Current.Resources["PreviewAccent"]
                };
                var button = new Button
                {
                    Content = bar, Padding = new Thickness(0), MinWidth = 0, MinHeight = 4, MaxWidth = 72,
                    HorizontalAlignment = HorizontalAlignment.Stretch, HorizontalContentAlignment = HorizontalAlignment.Stretch,
                    VerticalAlignment = VerticalAlignment.Bottom
                };
                AutomationProperties.SetName(button, LabelFor(item));
                ToolTipService.SetToolTip(button, $"{LabelFor(item)}\n{item.GetProperty("evidence")}");
                button.Click += async (_, _) => await Inspect(item.GetProperty("id").GetInt32());
                Grid.SetColumn(button, chart.ColumnDefinitions.Count);
                chart.ColumnDefinitions.Add(new ColumnDefinition());
                chart.Children.Add(button);
            }
        }
        mode.SelectionChanged += (_, _) => Draw();
        Draw();
        report.Children.Add(Card(Stack(Heading("Entry to wake"), mode, chart, info,
            Body("Up to 30 recent transitions, oldest first. Paler bars are kernel estimates. Dots indicate unknown durations. Elapsed time is not low-power residency."))));
    }

    private void AddChecks()
    {
        var chooser = Choose("Read-only check", "Requests", "Last wake", "Wake timers", "Armed devices", "Sleep states");
        var pane = new ScrollViewer();
        int sequence = 0;
        async Task Show()
        {
            int i = chooser.SelectedIndex, token = ++sequence, report = _version;
            if (i < 0) return;
            if (_checks.Length == 0) { pane.Content = Body("Scan or open a report on Overview."); return; }
            var meta = _checks[i];
            pane.Content = Body("Loading check results…");
            var data = await CallAsync(new { op = "check", index = i });
            if (token != sequence || report != _version) return;
            var content = Stack(Heading($"powercfg {meta.GetProperty("command")}"), Body(meta.GetProperty("help").ToString()));
            if (meta.GetProperty("at").GetString() is string at) content.Children.Add(Caption($"Checked {at} UTC"));
            pane.Content = Card(content);
            pane.ChangeView(null, 0, null);
            if (data.TryGetProperty("error", out var error))
            {
                content.Children.Add(Body($"Unavailable, not an empty result. {error}"));
                return;
            }
            if (i == 0)
            {
                var entries = data.GetProperty("entries").EnumerateArray().ToArray();
                if (entries.Length == 0)
                    content.Children.Add(Body(data.GetProperty("empty").GetBoolean()
                        ? "Windows listed no active requests at this instant." : "Request categories were not recognized. Check the original Windows text."));
                else
                {
                    var list = new ListView { MaxHeight = 188, ItemsSource = entries.Select(r => $"{r.GetProperty("category")}   •   {r.GetProperty("owner")}").ToArray() };
                    var reason = Body("");
                    AutomationProperties.SetName(list, "Requesting processes and drivers");
                    list.SelectionChanged += (_, _) =>
                    {
                        if (list.SelectedIndex < 0) return;
                        var r = entries[list.SelectedIndex];
                        reason.Text = $"{r.GetProperty("effect")}\n{r.GetProperty("owner")}\n{r.GetProperty("reason")}";
                    };
                    content.Children.Add(list);
                    content.Children.Add(reason);
                    list.SelectedIndex = 0;
                    content.Children.Add(Caption("Check for expected activity such as playback, save your work and scan again later. Avoid overriding unfamiliar requests."));
                }
            }
            if (i == 1) content.Children.Add(CrossCheck());
            if (i == 2)
            {
                var timers = data.GetProperty("timers").EnumerateArray().ToArray();
                if (timers.Length == 0) content.Children.Add(Body("No timer owner could be identified. Review the original response."));
                else
                {
                    var list = new ListView { MaxHeight = 190, ItemsSource = timers.Select(t => t.GetProperty("owner").ToString()).ToArray() };
                    AutomationProperties.SetName(list, "Timer owners");
                    var selected = Stack();
                    list.SelectionChanged += (_, _) =>
                    {
                        selected.Children.Clear();
                        if (list.SelectedIndex < 0) return;
                        var timer = timers[list.SelectedIndex];
                        selected.Children.Add(Body($"{timer.GetProperty("owner")}\nExpires {timer.GetProperty("expires")} (as reported, not converted to UTC)"));
                        if (timer.GetProperty("session").ValueKind == JsonValueKind.Number)
                        {
                            int id = timer.GetProperty("session").GetInt32();
                            selected.Children.Add(ActionButton($"Same owner • {_sessions[id].GetProperty("time")} UTC", () => Inspect(id)));
                        }
                        else selected.Children.Add(Caption("No exact earlier timer-owner match in this report."));
                    };
                    content.Children.Add(list);
                    content.Children.Add(selected);
                    content.Children.Add(Caption("A matching owner does not identify a particular scheduled task."));
                    list.SelectedIndex = 0;
                }
            }
            if (i == 3)
            {
                var armed = _sources.Select((s, index) => (s, index)).Where(x => x.s.GetProperty("armed").GetBoolean()).ToArray();
                if (armed.Length == 0) content.Children.Add(Body("No exact device label also appears in recorded wake sources."));
                else
                {
                    var matches = new ListView { MaxHeight = 190, ItemsSource = armed.Select(x =>
                        $"{x.s.GetProperty("ids").GetArrayLength()} wakes   •   {x.s.GetProperty("name")}").ToArray() };
                    AutomationProperties.SetName(matches, "Armed devices also named in history");
                    content.Children.Add(matches);
                    matches.SelectedIndex = 0;
                    content.Children.Add(ActionButton("Filter history to this source", () =>
                        matches.SelectedIndex < 0 ? Task.CompletedTask : SourceHistory(armed[matches.SelectedIndex].index)));
                }
            }
            if (i == 4)
            {
                var states = data.GetProperty("states").EnumerateArray().Select(s => s.ToString()).ToArray();
                content.Children.Add(Body(states.Length == 0 ? "Review Windows’ original list below." : "Available: " + string.Join(", ", states)));
            }
            var raw = Body(data.GetProperty("raw").ToString());
            raw.FontFamily = new FontFamily("Consolas");
            content.Children.Add(new Expander
            {
                Header = "Original Windows response  •  May contain private details", Content = raw,
                HorizontalAlignment = HorizontalAlignment.Stretch, HorizontalContentAlignment = HorizontalAlignment.Stretch
            });
            content.Children.Add(ActionButton("Copy query output", async () =>
            {
                if (!await ConfirmAsync("Copy original Windows response?",
                    "This may include local paths, names and device identifiers. The copy will be excluded from clipboard history and roaming.", "Copy locally")) return;
                var package = new DataPackage();
                package.SetText(raw.Text);
                if (!Clipboard.SetContentWithOptions(package, new ClipboardContentOptions { IsAllowedInHistory = false, IsRoamable = false }))
                    throw new InvalidOperationException("The Windows clipboard is unavailable.");
                Notify("Query output copied locally.");
            }));
        }
        chooser.SelectionChanged += async (_, _) => await GuardAsync(Show);
        AddPage("Power checks", "\uE945", Panel(chooser, pane), Show, ActionButton("Power & sleep settings", async () =>
        {
            if (!await ConfirmAsync("Open power settings on this PC?",
                "This opens local Windows Settings even if the report came from a different computer. Sleep will not change any settings.", "Open Settings")) return;
            if (!await Launcher.LaunchUriAsync(new Uri("ms-settings:powersleep")))
                Notify("Open Windows Settings > System > Power manually.", InfoBarSeverity.Warning);
        }));
    }

    private void AddHistory()
    {
        var query = new TextBox { Header = "Find", PlaceholderText = "Date, reason, source" };
        _search[2] = query;
        var mode = Modes();
        var evidence = Choose("Evidence", "All", "Under 5 minutes", "Unknown source", "No duration", "Kernel estimate");
        var order = Choose("Order", "Latest first", "Longest first", "Shortest first");
        var info = Body("");
        var list = new ListView();
        AutomationProperties.SetName(list, "Sleep and wake transitions");
        var detail = new ScrollViewer();
        JsonElement[] rows = [];
        void Render(int? focus = null)
        {
            bool Contains(JsonElement v) => v.ToString().Contains(query.Text.Trim(), StringComparison.OrdinalIgnoreCase);
            var available = _limitSource is int index ?
                _sources[index].GetProperty("ids").EnumerateArray().Select(id => _sessions[id.GetInt32()]) : _sessions.Reverse();
            var items = available.Where(s =>
                (mode.SelectedIndex == 0 || s.GetProperty("mode").ToString() == mode.SelectedItem?.ToString()) &&
                (Contains(s.GetProperty("time")) || Contains(s.GetProperty("start")) || Contains(s.GetProperty("end")) || Contains(s.GetProperty("reason")) || Contains(s.GetProperty("source"))) &&
                (evidence.SelectedIndex switch
                {
                    1 => Seconds(s) is < 300,
                    2 => s.GetProperty("wake_unknown").GetBoolean(),
                    3 => Seconds(s) == null,
                    4 => Seconds(s) != null && !s.GetProperty("explicit").GetBoolean(),
                    _ => true
                }));
            rows = (order.SelectedIndex switch
            {
                1 => items.OrderByDescending(Seconds),
                2 => items.OrderBy(s => Seconds(s) ?? long.MaxValue),
                _ => items
            }).ToArray();
            detail.Content = null;
            list.ItemsSource = rows.Select(LabelFor).ToArray();
            info.Text = rows.Length == 0 ? "No matching transitions. Clear filters or open another report on Overview."
                : $"{rows.Length} transitions   •   All times UTC   •   Select one to examine the event evidence.";
            if (_limitSource is int limited) info.Text += $"\nSource: {_sources[limited].GetProperty("name")}";
            if (rows.Length == 0) return;
            list.SelectedIndex = Math.Max(0, Array.FindIndex(rows, s => s.GetProperty("id").GetInt32() == focus));
            if (focus.HasValue) list.ScrollIntoView(list.SelectedItem);
        }
        list.SelectionChanged += (_, _) =>
        {
            int i = list.SelectedIndex;
            if (i < 0 || i >= rows.Length) return;
            var s = rows[i];
            var panel = Stack(Heading($"{s.GetProperty("mode")}   •   {Elapsed(Seconds(s))}"),
                Body($"{s.GetProperty("evidence")}\nEntered   {Known(s.GetProperty("start"))}\nWoke   {Known(s.GetProperty("end"))}"),
                Body($"Entry reason   {s.GetProperty("reason")}\nWake source   {s.GetProperty("source")}"));
            int selected = s.GetProperty("id").GetInt32();
            if (s.GetProperty("wake_unknown").GetBoolean())
                panel.Children.Add(Caption("No source text was recorded. Current requests, timers and devices cannot fill this gap."));
            var cross = _sleep.GetProperty("cross");
            if (cross.ValueKind == JsonValueKind.Object && cross.GetProperty("session").ValueKind == JsonValueKind.Number &&
                cross.GetProperty("session").GetInt32() == selected)
                panel.Children.Add(Body(cross.GetProperty("label").ToString()));
            int group = Array.FindIndex(_sources, source => source.GetProperty("ids").EnumerateArray().Any(id => id.GetInt32() == selected));
            if (group >= 0)
                panel.Children.Add(ActionButton("Inspect wake source", () =>
                {
                    _focusSource = group;
                    GoTo(3);
                    return Task.CompletedTask;
                }));
            panel.Children.Add(Heading("System log evidence"));
            foreach (var e in s.GetProperty("events").EnumerateArray())
            {
                var text = $"{e.GetProperty("provider")}   •   Event {e.GetProperty("id")}\n{e.GetProperty("logged")} UTC";
                foreach (string key in new[] { "record", "timer", "reason", "type", "state", "scenario", "activity" })
                    if (e.GetProperty(key).ValueKind != JsonValueKind.Null) text += $"\n{key}: {e.GetProperty(key)}";
                panel.Children.Add(Body(text));
            }
            panel.Children.Add(Caption("Log times are UTC. Explicit event 1 timestamps take precedence. Kernel-only elapsed times do not measure sleep residency."));
            detail.Content = Card(panel);
            detail.ChangeView(null, 0, null);
        };
        query.TextChanged += (_, _) => Render();
        foreach (var selector in new[] { mode, evidence, order }) selector.SelectionChanged += (_, _) => Render();
        int seen = 0;
        void Reset()
        {
            _limitSource = null;
            query.Text = "";
            mode.SelectedIndex = order.SelectedIndex = evidence.SelectedIndex = 0;
            Render();
        }
        query.KeyDown += (_, args) => { if (args.Key == VirtualKey.Escape) Reset(); };
        AddPage("History", "\uE81C", Panel(Stack(Columns(query, mode, evidence, order), info), Columns(list, detail)), () =>
        {
            if (_focusSession.HasValue || seen != _version)
            {
                query.Text = "";
                mode.SelectedIndex = order.SelectedIndex = evidence.SelectedIndex = 0;
                seen = _version;
            }
            Render(_focusSession);
            _focusSession = null;
            return Task.CompletedTask;
        }, ActionButton("Reset filters", () => { Reset(); return Task.CompletedTask; }));
    }

    private void AddSources()
    {
        var query = new TextBox { Header = "Find a wake source", PlaceholderText = "Device or source label" };
        _search[3] = query;
        var armed = new CheckBox { Content = "Captured armed devices only" };
        var info = Body("");
        var list = new ListView();
        var detail = new ScrollViewer();
        AutomationProperties.SetName(list, "Wake sources ranked by occurrences");
        int[] ids = [];
        void Show()
        {
            ids = Enumerable.Range(0, _sources.Length).Where(i =>
                _sources[i].GetProperty("name").ToString().Contains(query.Text.Trim(), StringComparison.OrdinalIgnoreCase) &&
                (armed.IsChecked != true || _sources[i].GetProperty("armed").GetBoolean())).ToArray();
            detail.Content = null;
            list.ItemsSource = ids.Select(i => $"{_sources[i].GetProperty("ids").GetArrayLength()} wakes    •    {_sources[i].GetProperty("name")}").ToArray();
            info.Text = ids.Length == 0 ? "No matching wake sources. Check filters and event coverage."
                : "Counts use wake events, not powercfg. An armed-device label match is not proof of causation.";
            if (ids.Length != 0)
            {
                list.SelectedIndex = Math.Max(0, Array.FindIndex(ids, i => i == _focusSource));
                if (_focusSource.HasValue) list.ScrollIntoView(list.SelectedItem);
            }
        }
        list.SelectionChanged += (_, _) =>
        {
            if (list.SelectedIndex < 0 || list.SelectedIndex >= ids.Length) return;
            int sourceId = ids[list.SelectedIndex];
            var source = _sources[sourceId];
            var sessions = source.GetProperty("ids").EnumerateArray().Select(e => e.GetInt32()).ToArray();
            var median = source.GetProperty("median");
            var times = new ListView { ItemsSource = sessions.Select(i => LabelFor(_sessions[i])).ToArray(), MaxHeight = 300 };
            AutomationProperties.SetName(times, "Transitions for this source");
            var open = ActionButton("Inspect selected transition", () => times.SelectedIndex < 0 ? Task.CompletedTask : Inspect(sessions[times.SelectedIndex]));
            times.SelectedIndex = 0;
            var frequency = new ProgressBar { Maximum = _sources[0].GetProperty("ids").GetArrayLength(), Value = sessions.Length };
            AutomationProperties.SetName(frequency, "Wake occurrences relative to the most frequent source");
            detail.Content = Card(Stack(Heading("Recorded wake source"), Body(source.GetProperty("name").ToString()), frequency,
                Body($"Latest   {source.GetProperty("latest")} UTC\nMedian interval   {Elapsed(median.ValueKind == JsonValueKind.Number ? median.GetInt64() : null)}\n" +
                    (source.GetProperty("armed").GetBoolean() ? "Matched the armed list at scan time." : "No confirmed armed-list match.")),
                ActionButton("Filter history to this source", () => SourceHistory(sourceId)), times, open));
        };
        query.TextChanged += (_, _) => Show();
        armed.Click += (_, _) => Show();
        int seen = 0;
        AddPage("Wake sources", "\uE9D2", Panel(Stack(Columns(query, armed), info), Columns(list, detail)), () =>
        {
            if (_focusSource.HasValue || seen != _version) { query.Text = ""; armed.IsChecked = false; seen = _version; }
            Show();
            _focusSource = null;
            return Task.CompletedTask;
        });
    }
}