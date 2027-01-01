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

    private static TextBlock Note(string text)
    {
        var note = Caption(text);
        note.TextWrapping = TextWrapping.Wrap;
        note.TextTrimming = TextTrimming.None;
        note.IsTextSelectionEnabled = true;
        return note;
    }

    private static TextBlock TitleText(string text)
    {
        var title = Heading(text);
        title.TextWrapping = TextWrapping.Wrap;
        title.TextTrimming = TextTrimming.None;
        title.IsTextSelectionEnabled = true;
        return title;
    }

    private static StackPanel Facts(params (string Name, string Value)[] facts)
    {
        var panel = new StackPanel { Spacing = 6 };
        foreach (var (name, value) in facts)
        {
            var field = RustyUi.Cell(value, true);
            field.TextTrimming = TextTrimming.None;
            field.TextWrapping = TextWrapping.Wrap;
            field.IsTextSelectionEnabled = true;
            panel.Children.Add(RustyUi.Cells((Note(name), 1), (field, 1.5)));
        }
        return panel;
    }

    private sealed record Column(string Label, double Weight, Func<JsonElement, string> Format, bool Numeric = false);

    private sealed partial class EvidenceList : ListView
    {
        private sealed record Entry(JsonElement Item);
        private readonly Column[] columns;
        public Grid Labels { get; }

        public EvidenceList(string name, params Column[] columns)
        {
            this.columns = columns;
            MaxHeight = 220;
            ItemContainerStyle = StyleFor("ResultItem");
            AutomationProperties.SetName(this, name);
            Labels = Cells(columns.Select(c => c.Label).ToArray(), true);
            Labels.Margin = new Thickness(12, 0, 14, 0);
        }

        public void Show(IEnumerable<JsonElement> items) => ItemsSource = items.Select(item => new Entry(item)).ToArray();

        private Grid Cells(string[] values, bool header) => RustyUi.Cells(columns.Select((column, i) =>
        {
            var field = RustyUi.Cell(values[i], column.Numeric, header);
            field.TextWrapping = TextWrapping.Wrap;
            field.MaxLines = 2;
            return ((FrameworkElement)field, column.Weight);
        }).ToArray());

        protected override void PrepareContainerForItemOverride(DependencyObject element, object item)
        {
            base.PrepareContainerForItemOverride(element, item);
            if (element is not ListViewItem container || item is not Entry entry) return;
            var values = columns.Select(c => c.Format(entry.Item)).ToArray();
            container.Content = Cells(values, false);
            string label = string.Join("   •   ", columns.Select((c, i) => $"{c.Label}: {values[i]}"));
            AutomationProperties.SetName(container, label);
            ToolTipService.SetToolTip(container, label);
        }
    }

    private static EvidenceList Transitions(string name) => new(name,
        new("Time · UTC", 1.3, s => s.GetProperty("time").ToString()),
        new("Mode", 1, s => s.GetProperty("mode").ToString()),
        new("Elapsed", 1.2, s => Elapsed(Seconds(s)), true));

    private static EvidenceList SourceList(string name) => new(name,
        new("Wake source", 2.5, s => s.GetProperty("name").ToString()),
        new("Wakes", .85, s => s.GetProperty("ids").GetArrayLength().ToString("N0"), true));

    private static (ScrollViewer Page, Grid Panes) Browser(FrameworkElement tools, EvidenceList list,
        ScrollViewer detail, FrameworkElement empty)
    {
        var panes = RustyUi.Pair(Card(Stack(list.Labels, list)), detail, 785, 1.08);
        var page = new ScrollViewer { Content = Stack(tools, empty, panes) };
        void Fit()
        {
            double room = Math.Clamp(page.ActualHeight - tools.ActualHeight - 12, 320, 960);
            list.MaxHeight = room - 64;
            detail.MaxHeight = panes.ActualWidth >= 785 ? room : double.PositiveInfinity;
        }
        page.SizeChanged += (_, _) => Fit();
        tools.SizeChanged += (_, _) => Fit();
        panes.SizeChanged += (_, _) => Fit();
        return (page, panes);
    }

    private Button OpenPage(string text, int index) => ActionButton(text, () => { GoTo(index); return Task.CompletedTask; });

    private StackPanel MissingReport(string message) => Stack(
        RustyUi.Empty("\uE708", "No report loaded", message), OpenPage("Go to Overview", 0));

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
        var report = Stack(RustyUi.Empty("\uE708", "Investigate an unexpected wake",
            "Scan while the problem is happening to compare current power requests with the recorded sleep and wake history."),
            RustyUi.Pair(
                RustyUi.Inset(Stack(Heading("Scan this PC"), Body("Run five read-only powercfg checks and search up to 3,000 recent System events. No elevation, monitoring or power changes."))),
                RustyUi.Inset(Stack(Heading("Review saved evidence"), Body("Open or drop a Sleep JSON or System event XML file from one PC, up to 24 MiB. Event history alone won’t include live power checks."))), 640));
        var status = Note("");
        status.Visibility = Visibility.Collapsed;
        var progress = new ProgressBar { IsIndeterminate = true, Visibility = Visibility.Collapsed };
        var commands = RustyUi.Toolbar();
        var overview = new ScrollViewer();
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
            overview.ChangeView(null, 0, null);
            status.Visibility = Visibility.Visible;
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
            finally
            {
                cancel.Visibility = Visibility.Collapsed;
                status.Visibility = ShowIf(status.Text.Length > 0);
                stopping = false;
            }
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
        overview.Content = Stack(status, progress, cancel, report);
        AddPage("Overview", "\uE708", overview, commands: commands);
        AddChecks();
        AddHistory();
        AddSources();
        var coverage = new Border();
        AddPage("Guide", "\uE946", new ScrollViewer { Content = Stack(
            RustyUi.Pair(coverage, Card(Stack(Heading("Keyboard shortcuts"),
                Facts(("Scan", "F5 or Ctrl+R"), ("Open", "Ctrl+O"), ("Save history", "Ctrl+E"), ("Search", "Ctrl+F"), ("Switch views", "Ctrl+1–5")))), 670),
            RustyUi.Pair(
                Card(Stack(Heading("How transitions match"), Body("Power-Troubleshooter event 1 provides explicit endpoints. Nearby Kernel-Power 42 and 107 events add context. Standalone 42/107 and Modern Standby 506/507 pairs are estimates and do not cross known restart boundaries. Incomplete endpoints remain visible."))),
                Card(Stack(Heading("Investigate unexpected wakes"), Body("Check requests during the problem. A display request need not prevent idle sleep. Compare the most recent wake with the event source and timer owner. A current request or armed device cannot fill in missing history."))), 670),
            Card(Stack(Heading("Keep reports private"), Body("One XML document or Sleep JSON from one PC, up to 24 MiB and 5,000 matching events. History includes dates, source labels and timer owners. Full reports also include original responses that can identify local accounts, paths and devices.")))) }, () =>
        {
            coverage.Child = _version == 0 ? RustyUi.Empty("\uE9D2", "Evidence coverage",
                "Scan or import a report to see which power checks and events were available.") : Card(Coverage());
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

    private StackPanel Coverage()
    {
        int Count(JsonValueKind kind) => _checks.Count(c => c.GetProperty("success").ValueKind == kind);
        var panel = Stack(Heading("Evidence coverage"), Facts(
            ("Checks completed", Count(JsonValueKind.True).ToString()),
            ("Unavailable", Count(JsonValueKind.False).ToString()),
            ("Not captured", Count(JsonValueKind.Null).ToString()),
            ("System events", _sleep.GetProperty("records").ToString()),
            ("Skipped or duplicate", _sleep.GetProperty("skipped").ToString())));
        if (_sleep.GetProperty("log_error").GetString() is string error) panel.Children.Add(Body($"System log unavailable: {error}"));
        if (_sleep.GetProperty("limited").GetBoolean()) panel.Children.Add(Note("The 3,000-event query limit was reached. Earlier endpoints may be missing."));
        return panel;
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
        panel.Children.Add(Note(check.GetProperty("label").ToString()));
        panel.Children.Add(Facts(("Query source", Known(check.GetProperty("source")))));
        if (check.GetProperty("session").ValueKind == JsonValueKind.Number)
        {
            int i = check.GetProperty("session").GetInt32();
            var session = _sessions[i];
            panel.Children.Add(Facts(("Event source", session.GetProperty("source").ToString()),
                ("Wake · UTC", Known(session.GetProperty("end")))));
            panel.Children.Add(ActionButton("Inspect recorded wake", () => Inspect(i)));
        }
        return panel;
    }

    private void Overview(StackPanel report)
    {
        report.Children.Clear();
        Border Tile(string title, string key, string hint) => RustyUi.Metric(title, Known(_sleep.GetProperty(key)), hint);
        report.Children.Add(RustyUi.Tiles(new[] { Tile("Active requests", "requests", "At check time only"),
            Tile("Timed transitions", "timed", "Explicit and estimated"), Tile("Unattributed wakes", "missing_wakes", "Wake time, no source") }, 195, 3));
        var coverage = Coverage();
        coverage.Children.Add(RustyUi.Toolbar(OpenPage("Power checks", 1), OpenPage("Review history", 2), OpenPage("Wake sources", 3)));
        var mode = Modes();
        mode.Header = null;
        mode.MinWidth = 176;
        AutomationProperties.SetName(mode, "Filter chart by mode");
        var chart = new Grid { Height = 112, ColumnSpacing = 4 };
        var info = Note("");
        var legend = Note("Up to 30 recent transitions, oldest first. Paler bars are kernel estimates. Dots indicate unknown durations. Elapsed time is not low-power residency.");
        var empty = RustyUi.Empty("\uE708", "No transitions to plot", _sessions.Length == 0
            ? "Check event coverage below or try another report with recorded sleep and wake events."
            : "Select another mode to review transitions from this report.");
        void Draw()
        {
            chart.Children.Clear();
            chart.ColumnDefinitions.Clear();
            var items = _sessions.Where(s => mode.SelectedIndex == 0 || s.GetProperty("mode").ToString() == mode.SelectedItem?.ToString()).TakeLast(30).ToArray();
            var seconds = items.Select(Seconds).OfType<long>().Order().ToArray();
            int n = seconds.Length;
            long? median = n == 0 ? null : (seconds[(n - 1) / 2] + seconds[n / 2]) / 2;
            chart.Visibility = info.Visibility = legend.Visibility = ShowIf(items.Length > 0);
            empty.Visibility = ShowIf(items.Length == 0);
            info.Text = $"{n} timed   •   Median {Elapsed(median)}   •   {seconds.Count(v => v < 300)} under five minutes. Select a column to inspect.";
            foreach (var item in items)
            {
                long? value = Seconds(item);
                var bar = new Border
                {
                    Height = Math.Max(1, 108.0 * (value ?? 0) / Math.Max(1L, seconds.LastOrDefault())),
                    Opacity = value == null ? .2 : item.GetProperty("explicit").GetBoolean() ? 1 : .55,
                    Background = (Brush)Application.Current.Resources["PreviewAccent"]
                };
                var button = new Button
                {
                    Content = bar, Padding = new Thickness(0), MinWidth = 0, MinHeight = 4, MaxWidth = 72,
                    HorizontalAlignment = HorizontalAlignment.Stretch, HorizontalContentAlignment = HorizontalAlignment.Stretch,
                    VerticalAlignment = VerticalAlignment.Bottom
                };
                AutomationProperties.SetName(button, $"{LabelFor(item)}   •   {item.GetProperty("evidence")}");
                ToolTipService.SetToolTip(button, $"{LabelFor(item)}\n{item.GetProperty("evidence")}");
                button.Click += async (_, _) => await Inspect(item.GetProperty("id").GetInt32());
                Grid.SetColumn(button, chart.ColumnDefinitions.Count);
                chart.ColumnDefinitions.Add(new ColumnDefinition());
                chart.Children.Add(button);
            }
        }
        mode.SelectionChanged += (_, _) => Draw();
        Draw();
        report.Children.Add(Card(Stack(Row(new Grid(), TitleText("Entry to wake"), mode), info, chart, legend, empty)));
        report.Children.Add(RustyUi.Pair(Card(CrossCheck()), Card(coverage), 690));
    }

    private void AddChecks()
    {
        var chooser = new ListView { MaxHeight = 370, ItemContainerStyle = StyleFor("ResultItem") };
        AutomationProperties.SetName(chooser, "Read-only power checks");
        var pane = new ScrollViewer();
        var checks = Card(Stack(Heading("Read-only checks"), chooser));
        checks.VerticalAlignment = VerticalAlignment.Top;
        var panes = RustyUi.Pair(checks, pane, 710, .42);
        var missing = MissingReport("Scan this PC or open a full Sleep report to review the powercfg responses.");
        var page = new ScrollViewer { Content = Stack(missing, panes) };
        page.SizeChanged += (_, e) => pane.MaxHeight = e.NewSize.Width >= 710 ? Math.Max(340, e.NewSize.Height) : double.PositiveInfinity;
        int sequence = 0, seen = 0;
        bool setting = false;
        async Task Show()
        {
            int i = chooser.SelectedIndex, token = ++sequence, report = _version;
            if (i < 0 || i >= _checks.Length) return;
            var meta = _checks[i];
            pane.Content = Note("Loading check results…");
            var data = await CallAsync(new { op = "check", index = i });
            if (token != sequence || report != _version) return;
            var content = Stack(TitleText($"powercfg {meta.GetProperty("command")}"), Body(meta.GetProperty("help").ToString()));
            if (meta.GetProperty("at").GetString() is string at) content.Children.Add(Note($"Checked {at} UTC"));
            pane.Content = Card(content);
            pane.ChangeView(null, 0, null);
            if (data.TryGetProperty("error", out var error))
            {
                content.Children.Add(RustyUi.Inset(Stack(Heading("No reading available"), Body(error.ToString()),
                    Note("An unavailable check does not mean the result was empty."))));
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
                    var list = new EvidenceList("Requesting processes and drivers",
                        new("Request", 1, r => r.GetProperty("category").ToString()),
                        new("Owner", 2.3, r => r.GetProperty("owner").ToString()));
                    list.Show(entries);
                    var reason = Stack();
                    list.SelectionChanged += (_, _) =>
                    {
                        if (list.SelectedIndex < 0) return;
                        var r = entries[list.SelectedIndex];
                        reason.Children.Clear();
                        reason.Children.Add(TitleText(r.GetProperty("effect").ToString()));
                        reason.Children.Add(Body(r.GetProperty("owner").ToString()));
                        reason.Children.Add(Note(r.GetProperty("reason").ToString()));
                    };
                    content.Children.Add(list.Labels);
                    content.Children.Add(list);
                    content.Children.Add(RustyUi.Inset(reason));
                    list.SelectedIndex = 0;
                    content.Children.Add(Note("Check for expected activity such as playback, save your work and scan again later. Avoid overriding unfamiliar requests."));
                }
            }
            if (i == 1) content.Children.Add(CrossCheck());
            if (i == 2)
            {
                var timers = data.GetProperty("timers").EnumerateArray().ToArray();
                if (timers.Length == 0) content.Children.Add(Body("No timer owner could be identified. Review the original response."));
                else
                {
                    var list = new EvidenceList("Timer owners", new("Owner", 1.7, t => t.GetProperty("owner").ToString()),
                        new("Expires as reported", 1, t => Known(t.GetProperty("expires")), true));
                    list.Show(timers);
                    var selected = Stack();
                    list.SelectionChanged += (_, _) =>
                    {
                        selected.Children.Clear();
                        if (list.SelectedIndex < 0) return;
                        var timer = timers[list.SelectedIndex];
                        selected.Children.Add(Body(timer.GetProperty("owner").ToString()));
                        selected.Children.Add(Note($"Expires {Known(timer.GetProperty("expires"))} (as reported, not converted to UTC)"));
                        if (timer.GetProperty("session").ValueKind == JsonValueKind.Number)
                        {
                            int id = timer.GetProperty("session").GetInt32();
                            selected.Children.Add(Note($"Same owner · {_sessions[id].GetProperty("time")} UTC"));
                            selected.Children.Add(ActionButton("Inspect matching transition", () => Inspect(id)));
                        }
                        else selected.Children.Add(Note("No exact earlier timer-owner match in this report."));
                    };
                    content.Children.Add(list.Labels);
                    content.Children.Add(list);
                    content.Children.Add(RustyUi.Inset(selected));
                    content.Children.Add(Note("A matching owner does not identify a particular scheduled task."));
                    list.SelectedIndex = 0;
                }
            }
            if (i == 3)
            {
                var armed = _sources.Select((s, index) => (s, index)).Where(x => x.s.GetProperty("armed").GetBoolean()).ToArray();
                if (armed.Length == 0) content.Children.Add(Body("No exact device label also appears in recorded wake sources."));
                else
                {
                    var matches = SourceList("Armed devices also named in history");
                    matches.Show(armed.Select(x => x.s));
                    content.Children.Add(matches.Labels);
                    content.Children.Add(matches);
                    matches.SelectedIndex = 0;
                    content.Children.Add(ActionButton("Filter history to this source", () =>
                        matches.SelectedIndex < 0 ? Task.CompletedTask : SourceHistory(armed[matches.SelectedIndex].index)));
                }
            }
            if (i == 4)
            {
                var states = data.GetProperty("states").EnumerateArray().Select(s => s.ToString()).ToArray();
                if (states.Length == 0) content.Children.Add(Body("Review Windows’ original list below."));
                else content.Children.Add(Stack(Heading("Available sleep states"), RustyUi.Toolbar(states.Select(RustyUi.Badge).ToArray())));
            }
            var raw = Body(data.GetProperty("raw").ToString());
            raw.FontFamily = new FontFamily("Consolas");
            content.Children.Add(new Expander
            {
                Header = new TextBlock { Text = "Original Windows response  •  May contain private details", TextWrapping = TextWrapping.Wrap },
                Content = new ScrollViewer { MaxHeight = 320, Content = raw },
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
        chooser.SelectionChanged += async (_, _) => { if (!setting) await GuardAsync(Show); };
        async Task OpenChecks()
        {
            missing.Visibility = ShowIf(_checks.Length == 0);
            panes.Visibility = ShowIf(_checks.Length > 0);
            if (_checks.Length == 0) return;
            if (seen != _version)
            {
                int selected = Math.Max(0, chooser.SelectedIndex);
                setting = true;
                chooser.Items.Clear();
                foreach (var check in _checks)
                {
                    var state = check.GetProperty("success").ValueKind switch
                    {
                        JsonValueKind.True => "Completed",
                        JsonValueKind.False => "Unavailable",
                        _ => "Not captured"
                    };
                    string name = check.GetProperty("name").ToString();
                    var row = Stack(Heading(name), Caption(state));
                    row.Spacing = 1;
                    var item = new ListViewItem { Content = row };
                    AutomationProperties.SetName(item, $"{name}: {state}");
                    chooser.Items.Add(item);
                }
                chooser.SelectedIndex = Math.Min(selected, _checks.Length - 1);
                setting = false;
                seen = _version;
            }
            await Show();
        }
        AddPage("Power checks", "\uE945", page, OpenChecks, ActionButton("Power & sleep settings", async () =>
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
        var info = Note("");
        var list = Transitions("Sleep and wake transitions");
        var detail = new ScrollViewer();
        var tools = Card(Stack(RustyUi.Tiles(new FrameworkElement[] { query, mode, evidence, order }, 175, 4), info));
        var empty = new Border();
        var (page, panes) = Browser(tools, list, detail, empty);
        JsonElement[] rows = [];
        bool resetting = false;
        void Render(int? focus = null)
        {
            if (resetting) return;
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
            list.Show(rows);
            info.Text = $"{rows.Length:N0} transitions   •   All times UTC   •   Select one to examine event evidence.";
            if (_limitSource is int limited) info.Text += $"\nSource: {_sources[limited].GetProperty("name")}";
            panes.Visibility = ShowIf(rows.Length > 0);
            empty.Visibility = ShowIf(rows.Length == 0);
            if (rows.Length == 0)
            {
                empty.Child = _version == 0 ? MissingReport("Scan or open a report on Overview to inspect sleep and wake events.")
                    : RustyUi.Empty("\uE81C", "No matching transitions", _sessions.Length > 0
                        ? "Reset filters or try a different date, reason or source." : "Check event coverage on Overview or open a report with System events.");
                return;
            }
            list.SelectedIndex = Math.Max(0, Array.FindIndex(rows, s => s.GetProperty("id").GetInt32() == focus));
            if (focus.HasValue) list.ScrollIntoView(list.SelectedItem);
        }
        list.SelectionChanged += (_, _) =>
        {
            int i = list.SelectedIndex;
            if (i < 0 || i >= rows.Length) return;
            var s = rows[i];
            var panel = Stack(RustyUi.Toolbar(TitleText(s.GetProperty("mode").ToString()), RustyUi.Badge(Elapsed(Seconds(s)))),
                Note(s.GetProperty("evidence").ToString()),
                Facts(("Entered · UTC", Known(s.GetProperty("start"))), ("Woke · UTC", Known(s.GetProperty("end"))),
                    ("Entry reason", Known(s.GetProperty("reason"))), ("Wake source", Known(s.GetProperty("source")))));
            int selected = s.GetProperty("id").GetInt32();
            if (s.GetProperty("wake_unknown").GetBoolean())
                panel.Children.Add(Note("No source text was recorded. Current requests, timers and devices cannot fill this gap."));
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
                var record = Stack(TitleText($"{e.GetProperty("provider")}   •   Event {e.GetProperty("id")}"),
                    Note($"{e.GetProperty("logged")} UTC"));
                var fields = new List<(string, string)>();
                foreach (string key in new[] { "record", "timer", "reason", "type", "state", "scenario", "activity" })
                    if (e.GetProperty(key).ValueKind != JsonValueKind.Null)
                        fields.Add((char.ToUpperInvariant(key[0]) + key[1..], e.GetProperty(key).ToString()));
                if (fields.Count > 0) record.Children.Add(Facts(fields.ToArray()));
                panel.Children.Add(RustyUi.Inset(record));
            }
            panel.Children.Add(Note("Log times are UTC. Explicit event 1 timestamps take precedence. Kernel-only elapsed times do not measure sleep residency."));
            detail.Content = Card(panel);
            detail.ChangeView(null, 0, null);
        };
        query.TextChanged += (_, _) => Render();
        foreach (var selector in new[] { mode, evidence, order }) selector.SelectionChanged += (_, _) => Render();
        int seen = 0;
        void ClearFields()
        {
            resetting = true;
            query.Text = "";
            mode.SelectedIndex = order.SelectedIndex = evidence.SelectedIndex = 0;
            resetting = false;
        }
        void Reset()
        {
            _limitSource = null;
            ClearFields();
            Render();
        }
        query.KeyDown += (_, args) => { if (args.Key == VirtualKey.Escape) Reset(); };
        AddPage("History", "\uE81C", page, () =>
        {
            if (_focusSession.HasValue || seen != _version)
            {
                ClearFields();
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
        var info = Note("");
        var list = SourceList("Wake sources ranked by occurrences");
        var detail = new ScrollViewer();
        armed.VerticalAlignment = VerticalAlignment.Bottom;
        var tools = Card(Stack(RustyUi.Pair(query, armed, 570, 1.3), info));
        var empty = new Border();
        var (page, panes) = Browser(tools, list, detail, empty);
        int[] ids = [];
        void Show()
        {
            ids = Enumerable.Range(0, _sources.Length).Where(i =>
                _sources[i].GetProperty("name").ToString().Contains(query.Text.Trim(), StringComparison.OrdinalIgnoreCase) &&
                (armed.IsChecked != true || _sources[i].GetProperty("armed").GetBoolean())).ToArray();
            detail.Content = null;
            list.Show(ids.Select(i => _sources[i]));
            info.Text = $"{ids.Length:N0} sources   •   Counts use wake events, not powercfg. An armed-device label match is not proof of causation.";
            panes.Visibility = ShowIf(ids.Length > 0);
            empty.Visibility = ShowIf(ids.Length == 0);
            if (ids.Length != 0)
            {
                list.SelectedIndex = Math.Max(0, Array.FindIndex(ids, i => i == _focusSource));
                if (_focusSource.HasValue) list.ScrollIntoView(list.SelectedItem);
            }
            else empty.Child = _version == 0 ? MissingReport("Scan or open a report to examine the source labels recorded by Windows.")
                : RustyUi.Empty("\uE9D2", "No matching wake sources", _sources.Length > 0
                    ? "Clear your search or include sources that weren’t captured as armed." : "Check the report’s event coverage on Overview.");
        }
        list.SelectionChanged += (_, _) =>
        {
            if (list.SelectedIndex < 0 || list.SelectedIndex >= ids.Length) return;
            int sourceId = ids[list.SelectedIndex];
            var source = _sources[sourceId];
            var sessions = source.GetProperty("ids").EnumerateArray().Select(e => e.GetInt32()).ToArray();
            var median = source.GetProperty("median");
            var times = Transitions("Transitions for this source");
            times.Show(sessions.Select(i => _sessions[i]));
            var open = ActionButton("Inspect selected transition", () => times.SelectedIndex < 0 ? Task.CompletedTask : Inspect(sessions[times.SelectedIndex]));
            times.SelectedIndex = 0;
            var frequency = new ProgressBar { Maximum = _sources[0].GetProperty("ids").GetArrayLength(), Value = sessions.Length };
            AutomationProperties.SetName(frequency, "Wake occurrences relative to the most frequent source");
            detail.Content = Card(Stack(TitleText(source.GetProperty("name").ToString()),
                Note($"{sessions.Length:N0} wakes · Most frequent source: {_sources[0].GetProperty("ids").GetArrayLength():N0}"), frequency,
                Facts(("Latest · UTC", source.GetProperty("latest").ToString()),
                    ("Median interval", Elapsed(median.ValueKind == JsonValueKind.Number ? median.GetInt64() : null))),
                Note(source.GetProperty("armed").GetBoolean() ? "Matched the armed list at scan time." : "No confirmed armed-list match."),
                ActionButton("Filter history to this source", () => SourceHistory(sourceId)), times.Labels, times, open));
            detail.ChangeView(null, 0, null);
        };
        query.TextChanged += (_, _) => Show();
        armed.Click += (_, _) => Show();
        int seen = 0;
        void Reset()
        {
            armed.IsChecked = false;
            query.Text = "";
            Show();
        }
        query.KeyDown += (_, args) => { if (args.Key == VirtualKey.Escape) Reset(); };
        AddPage("Wake sources", "\uE9D2", page, () =>
        {
            if (_focusSource.HasValue || seen != _version) { query.Text = ""; armed.IsChecked = false; seen = _version; }
            Show();
            _focusSource = null;
            return Task.CompletedTask;
        }, ActionButton("Reset filters", () => { Reset(); return Task.CompletedTask; }));
    }
}