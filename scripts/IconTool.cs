// Windows Forms, .NET Framework 4.x. Build with IconRules.cs.
using System;
using System.Drawing;
using System.IO;
using System.Runtime.InteropServices;
using System.Windows.Forms;

[assembly: System.Reflection.AssemblyProduct("MacDock")]
[assembly: System.Reflection.AssemblyTitle("MacDock IconTool")]
[assembly: System.Reflection.AssemblyVersion("49.8.0.0")]
[assembly: System.Reflection.AssemblyFileVersion("49.8.0.0")]
[assembly: System.Reflection.AssemblyInformationalVersion("49.8.0.0")]

namespace MacDockTools
{
    public sealed class IconTool : Form
    {
        readonly IconRules rules;
        readonly ComboBox apps = new ComboBox();
        readonly CheckBox automatic = new CheckBox();
        readonly NumericUpDown percent = new NumericUpDown();
        readonly Label target, source, status;
        readonly Button save, reset, choose, native;
        readonly PictureBox preview = new PictureBox();
        readonly Color muted = Color.FromArgb(86, 101, 121);
        readonly Color blue = Color.FromArgb(21, 92, 202);
        string png;

        [DllImport("user32.dll")]
        static extern bool SetProcessDPIAware();

        [STAThread]
        public static void Main()
        {
            SetProcessDPIAware();
            Application.EnableVisualStyles();
            Application.SetCompatibleTextRenderingDefault(false);
            try
            {
                string root = Path.Combine(Environment.GetEnvironmentVariable("APPDATA") ?? "",
                    "MacDock-Preview-V2");
                using (var form = new IconTool(new IconRules(root))) Application.Run(form);
            }
            catch (Exception ex)
            {
                MessageBox.Show(ex.Message, IconText.Pick("MacDock 图标工具", "MacDock Icon Tool"), MessageBoxButtons.OK, MessageBoxIcon.Error);
            }
        }

        public IconTool(IconRules rules)
        {
            this.rules = rules;
            SuspendLayout();
            Text = IconText.Pick("MacDock  ·  图标工具", "MacDock  ·  Icon Tool");
            StartPosition = FormStartPosition.CenterScreen;
            FormBorderStyle = FormBorderStyle.FixedSingle;
            MaximizeBox = false;
            ShowIcon = false;
            Font = new Font(IconText.Chinese ? "Microsoft YaHei UI" : "Segoe UI", 10);
            BackColor = Color.White;
            ForeColor = Color.FromArgb(26, 37, 57);
            AutoScroll = true;
            ClientSize = new Size(588, 458);

            Caption(IconText.Pick("程序坞图标", "Dock icons"), 28, 18, 520, 36).Font = new Font(Font.FontFamily, 16, FontStyle.Bold);
            Caption(IconText.Pick("优先选择已固定的应用。调整只在 MacDock 中生效。", "Pick a pinned app or browse for one. Changes only affect MacDock."), 30, 56, 528, 24);
            apps.DropDownStyle = ComboBoxStyle.DropDownList;
            apps.AccessibleName = IconText.Pick("选择应用", "Choose an app");
            apps.FormattingEnabled = true;
            apps.Format += delegate(object sender, ListControlConvertEventArgs e) {
                string spec = (string)e.ListItem;
                int pos = spec.LastIndexOf('\\');
                e.Value = pos < 0 ? spec : spec.Substring(pos + 1);
            };
            apps.SetBounds(32, 93, 398, 30);
            Controls.Add(apps);
            ActionButton(IconText.Pick("浏览应用…", "Browse…"), 442, 89, 114, BrowseApp);
            target = Caption("", 30, 126, 528, 26);
            target.ForeColor = muted;

            preview.SetBounds(32, 170, 96, 96);
            preview.BackColor = Color.FromArgb(224, 231, 243);
            preview.SizeMode = PictureBoxSizeMode.Zoom;
            preview.Padding = new Padding(8);
            preview.Paint += delegate(object sender, PaintEventArgs e) {
                if (preview.Image == null)
                    TextRenderer.DrawText(e.Graphics, png == null ? IconText.Pick("应用原图", "App icon") : IconText.Pick("无预览", "No preview"), Font,
                        preview.ClientRectangle, muted, TextFormatFlags.HorizontalCenter | TextFormatFlags.VerticalCenter);
            };
            Controls.Add(preview);
            Caption(IconText.Pick("图标来源", "Icon source"), 150, 164, 398, 23).Font = new Font(Font, FontStyle.Bold);
            source = Caption("", 150, 188, 406, 27);
            source.ForeColor = muted;
            choose = ActionButton(IconText.Pick("选择 PNG…", "Choose PNG…"), 152, 226, 128, BrowseImage);
            native = ActionButton(IconText.Pick("使用应用原图", "Use app icon"), 292, 226, 140, delegate { SetSource(null); Status(""); });

            Caption(IconText.Pick("图标大小", "Icon size"), 30, 286, 112, 32).Font = new Font(Font, FontStyle.Bold);
            automatic.Text = IconText.Pick("自动平衡", "Auto balance");
            automatic.SetBounds(152, 286, 112, 32);
            automatic.Checked = true;
            Controls.Add(automatic);
            percent.Minimum = 50;
            percent.Maximum = 100;
            percent.Value = 90;
            percent.AccessibleName = IconText.Pick("图标主体占比，百分比", "Icon size as a percentage of the frame");
            percent.SetBounds(292, 289, 78, 28);
            Controls.Add(percent);
            Caption("%", 374, 286, 34, 32);
            Caption(IconText.Pick("取消自动平衡后，可将图标主体调到图标框的 50% 至 100%。", "Turn off auto balance to set the icon size from 50% to 100%."), 30, 325, 528, 28).ForeColor = muted;

            status = Caption("", 30, 366, 528, 28);
            reset = ActionButton(IconText.Pick("恢复默认", "Reset"), 316, 400, 112, ResetApp);
            save = ActionButton(IconText.Pick("保存设置", "Save"), 440, 400, 116, SaveApp);
            save.FlatStyle = FlatStyle.Flat;
            save.FlatAppearance.BorderSize = 0;
            save.BackColor = blue;
            save.ForeColor = Color.White;

            apps.SelectedIndexChanged += delegate { LoadApp(); };
            automatic.CheckedChanged += delegate { percent.Enabled = !automatic.Checked; Status(""); };
            percent.ValueChanged += delegate { Status(""); };
            foreach (string spec in rules.Targets()) AddApp(spec);
            if (apps.Items.Count > 0) apps.SelectedIndex = 0;
            else LoadApp();

            AutoScaleDimensions = new SizeF(96, 96);
            AutoScaleMode = AutoScaleMode.Dpi;
            ResumeLayout(true);
        }

        Label Caption(string text, int x, int y, int width, int height)
        {
            var label = new Label { Text = text, AutoEllipsis = true, UseMnemonic = false,
                TextAlign = ContentAlignment.MiddleLeft };
            label.SetBounds(x, y, width, height);
            Controls.Add(label);
            return label;
        }

        Button ActionButton(string text, int x, int y, int width, EventHandler click)
        {
            var button = new Button { Text = text, UseVisualStyleBackColor = true };
            button.SetBounds(x, y, width, 36);
            button.Click += click;
            Controls.Add(button);
            return button;
        }

        void Status(string message, bool error = false)
        {
            status.Text = message;
            status.ForeColor = error ? Color.Firebrick : blue;
        }

        string Spec { get { return (string)apps.SelectedItem; } }

        int AddApp(string spec)
        {
            for (int i = 0; i < apps.Items.Count; ++i)
                if (String.Equals((string)apps.Items[i], spec, StringComparison.OrdinalIgnoreCase)) return i;
            return apps.Items.Add(spec);
        }

        void BrowseApp(object sender, EventArgs e)
        {
            using (var dialog = new OpenFileDialog { Title = IconText.Pick("选择应用或已固定的快捷方式", "Choose an app or pinned shortcut"),
                Filter = IconText.Pick("应用和快捷方式 (*.exe;*.lnk)|*.exe;*.lnk", "Apps and shortcuts (*.exe;*.lnk)|*.exe;*.lnk"), DereferenceLinks = false })
            {
                if (dialog.ShowDialog(this) == DialogResult.OK) apps.SelectedIndex = AddApp(dialog.FileName);
            }
        }

        void LoadApp()
        {
            bool active = Spec != null;
            target.Text = active ? Spec : IconText.Pick("没有已固定的应用，可点「浏览应用」选择 EXE 或快捷方式。", "No pinned apps. Use Browse to choose an EXE or shortcut.");
            var rule = active ? rules.Find(Spec) : null;
            string path = rule == null ? null : rules.ImagePath(rule);
            SetSource(path);
            if (path != null) source.Text = IconText.Pick("已保存的 PNG 图片", "Saved PNG");
            automatic.Checked = rule == null || rule.Size == 0;
            percent.Value = automatic.Checked ? 90 : Math.Max(50, Math.Min(100, rule.Size));
            save.Enabled = choose.Enabled = automatic.Enabled = active;
            reset.Enabled = rule != null;
            percent.Enabled = active && !automatic.Checked;
            if (rule != null && !String.IsNullOrEmpty(rule.Image) && path == null)
                Status(IconText.Pick("已保存的图片不存在，当前使用应用原图。", "PNG not found. Using the app icon."), true);
            else Status(IconText.Pick("保存或恢复后，请退出并重新打开 MacDock。", "Restart MacDock after saving or resetting."));
        }

        void SetSource(string file)
        {
            png = file;
            native.Enabled = png != null;
            source.Text = png == null ? IconText.Pick("使用应用自带的图标", "Using the app icon") : Path.GetFileName(png);
            var old = preview.Image;
            preview.Image = null;
            if (old != null) old.Dispose();
            if (png != null)
            {
                try { preview.Image = Thumbnail(png); }
                catch (Exception) { /* An unavailable preview must not block restoring the default. */ }
            }
            preview.Invalidate();
        }

        // Decode a bounded local PNG and release the file immediately.
        static Bitmap Thumbnail(string file)
        {
            if (file.Length < 4 || file[1] != ':' || file[2] != '\\' || file.IndexOf(':', 2) >= 0)
                return null;
            if (new DriveInfo(file.Substring(0, 3)).DriveType == DriveType.Network) return null;
            using (var input = File.OpenRead(file))
            using (var reader = new BinaryReader(input))
            {
                if (input.Length < 33 || input.Length > 4 * 1024 * 1024 ||
                    reader.ReadUInt64() != 0x0a1a0a0d474e5089UL ||
                    reader.ReadUInt32() != 0x0d000000 || reader.ReadUInt32() != 0x52444849) return null;
                int w = System.Net.IPAddress.NetworkToHostOrder(reader.ReadInt32());
                int h = System.Net.IPAddress.NetworkToHostOrder(reader.ReadInt32());
                if (w < 1 || h < 1 || w > 2048 || h > 2048) return null;
                input.Position = 0;
                using (var image = Image.FromStream(input, false, true))
                {
                    double scale = Math.Min(1.0, 192.0 / Math.Max(w, h));
                    return new Bitmap(image, Math.Max(1, (int)(w * scale)), Math.Max(1, (int)(h * scale)));
                }
            }
        }

        void BrowseImage(object sender, EventArgs e)
        {
            using (var dialog = new OpenFileDialog { Title = IconText.Pick("选择图标", "Choose an icon"), Filter = IconText.Pick("PNG 图片 (*.png)|*.png", "PNG images (*.png)|*.png") })
            {
                if (dialog.ShowDialog(this) != DialogResult.OK) return;
                SetSource(dialog.FileName);
                Status(preview.Image == null ? IconText.Pick("无法预览，请确认选择了有效的 PNG 图片。", "Cannot preview this file. Choose a valid PNG.") : "", preview.Image == null);
            }
        }

        void SaveApp(object sender, EventArgs e)
        {
            try
            {
                rules.Save(Spec, png, automatic.Checked ? 0 : (int)percent.Value);
                LoadApp();
                Status(IconText.Pick("已保存。请退出并重新打开 MacDock。", "Saved. Restart MacDock to apply."));
            }
            catch (Exception ex) { Status(ex.Message, true); }
        }

        void ResetApp(object sender, EventArgs e)
        {
            try
            {
                rules.Reset(Spec);
                LoadApp();
                Status(IconText.Pick("已恢复默认。请退出并重新打开 MacDock。", "Defaults restored. Restart MacDock to apply."));
            }
            catch (Exception ex) { Status(ex.Message, true); }
        }

        protected override void Dispose(bool disposing)
        {
            if (disposing && preview.Image != null) { preview.Image.Dispose(); preview.Image = null; }
            base.Dispose(disposing);
        }
    }
}
