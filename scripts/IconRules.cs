// Shared by the Windows GUI and Set-DockIcon.ps1. Uses only .NET Framework.
using System;
using System.Collections.Generic;
using System.Drawing;
using System.Drawing.Imaging;
using System.IO;
using System.Linq;
using System.Text;
using System.Web.Script.Serialization;

namespace MacDockTools
{
    internal static class IconText
    {
        internal static bool Chinese
        {
            get
            {
                switch (System.Globalization.CultureInfo.CurrentUICulture.LCID)
                {
                    case 0x0004: case 0x0804: case 0x1004: case 0x7804: return true;
                    default: return false;
                }
            }
        }
        internal static string Pick(string zh, string en) { return Chinese ? zh : en; }
    }

    public sealed class IconRule
    {
        public string Target;
        public string Image;
        public int Size;
    }

    public sealed class IconRules
    {
        private readonly string root, folder, file;
        private static readonly StringComparer Match = StringComparer.OrdinalIgnoreCase;
        private static readonly Encoding Utf8 = new UTF8Encoding(false, true);
        private readonly JavaScriptSerializer json = new JavaScriptSerializer();

        public IconRules(string dataRoot)
        {
            if (String.IsNullOrWhiteSpace(dataRoot) || !Path.IsPathRooted(dataRoot))
                throw new ArgumentException(IconText.Pick("无法确定 MacDock 的数据目录。", "Cannot find the MacDock data folder."));
            root = dataRoot;
            folder = Path.Combine(root, "icon-adjustments");
            file = Path.Combine(folder, "icons.json");
        }

        // Read the current pins and recent launch specs. Never write the Dock's main settings.
        public string[] Targets()
        {
            var names = new List<string>();
            string config = Path.Combine(root, "config.json");
            if (File.Exists(config))
            {
                var settings = json.DeserializeObject(File.ReadAllText(config, Utf8)) as Dictionary<string, object>;
                object items;
                if (settings != null && settings.TryGetValue("Pinned", out items) && items is object[])
                    names.AddRange(((object[])items).OfType<string>());
                if (settings != null && settings.TryGetValue("Recent", out items) && items is object[])
                {
                    foreach (var entry in ((object[])items).OfType<Dictionary<string, object>>())
                    {
                        object launch;
                        if (entry.TryGetValue("Launch", out launch) && launch is string)
                            names.Add((string)launch);
                    }
                }
            }
            names.AddRange(Read().Select(r => r.Target));
            return names.Where(n => !String.IsNullOrWhiteSpace(n) && !Match.Equals(n, "macdock:apps"))
                .Distinct(Match).ToArray();
        }

        private List<IconRule> Read()
        {
            if (!File.Exists(file)) return new List<IconRule>();
            var items = json.Deserialize<List<IconRule>>(File.ReadAllText(file, Utf8));
            if (items == null || items.Any(r => r == null || String.IsNullOrWhiteSpace(r.Target)
                || (r.Size != 0 && (r.Size < 50 || r.Size > 100))
                || (!String.IsNullOrEmpty(r.Image) && !IsCopy(r.Image))))
                throw new InvalidDataException(IconText.Pick("图标配置内容有误，已停止写入，请检查 icons.json。", "Invalid icons.json. No changes saved."));
            return items;
        }

        private static bool IsCopy(string name)
        {
            Guid id;
            return !String.IsNullOrEmpty(name) && name.EndsWith(".png", StringComparison.Ordinal)
                && name.Length == 36 && Guid.TryParseExact(name.Substring(0, 32), "N", out id);
        }

        public IconRule Find(string target)
        {
            return Read().LastOrDefault(r => Match.Equals(r.Target, target));
        }

        public string ImagePath(IconRule rule)
        {
            if (rule == null || !IsCopy(rule.Image)) return null;
            string path = Path.Combine(folder, rule.Image);
            return File.Exists(path) ? path : null;
        }

        private string CopyPng(string path, IconRule prior)
        {
            if (String.IsNullOrEmpty(path)) return null;
            path = Path.GetFullPath(path);
            if (path.StartsWith(@"\\") || !Match.Equals(Path.GetExtension(path), ".png")
                || !File.Exists(path) || new FileInfo(path).Length > 4 * 1024 * 1024)
                throw new ArgumentException(IconText.Pick("请使用不超过 4 MB 的本地 PNG 图片。", "Choose a local PNG up to 4 MB."));
            if (Match.Equals(path, ImagePath(prior))) return prior.Image;
            byte[] data = File.ReadAllBytes(path);
            if (data.Length < 33 || !data.Take(8).SequenceEqual(new byte[]{137,80,78,71,13,10,26,10}))
                throw new InvalidDataException(IconText.Pick("请选择有效的 PNG 图片。", "Choose a valid PNG."));
            for (int i = 16; i <= 20; i += 4)
                if (data[i] != 0 || data[i+1] != 0 || data[i+2] * 256 + data[i+3] > 2048)
                    throw new InvalidDataException(IconText.Pick("图片宽高不能超过 2048 像素。", "Image must be at most 2048 × 2048 pixels."));
            using (var stream = new MemoryStream(data))
            using (var original = Image.FromStream(stream, true, true))
            using (var bitmap = new Bitmap(original))
            {
                bool visible = false;
                for (int y = 0; y < bitmap.Height && !visible; y++)
                    for (int x = 0; x < bitmap.Width; x++)
                        if (bitmap.GetPixel(x,y).A >= 16) { visible = true; break; }
                if (!visible) throw new InvalidDataException(IconText.Pick("图片是透明的，请换一张可见的图标。", "This icon is fully transparent. Choose a visible icon."));
                string name = Guid.NewGuid().ToString("N") + ".png";
                // Re-encode the pixels to leave the original path and image metadata out of the copy.
                using (var dst = new FileStream(Path.Combine(folder, name), FileMode.CreateNew, FileAccess.Write))
                    bitmap.Save(dst, ImageFormat.Png);
                return name;
            }
        }

        public void Reset(string target) { Save(target, null, 0); }

        public void Save(string target, string png, int size)
        {
            if (String.IsNullOrWhiteSpace(target) || Match.Equals(target, "macdock:apps"))
                throw new ArgumentException(IconText.Pick("请先选择要调整的应用。", "Choose an app first."));
            if (size != 0 && (size < 50 || size > 100))
                throw new ArgumentOutOfRangeException("size", IconText.Pick("大小可选 50 到 100，自动为 0。", "Use 50 to 100, or 0 for automatic sizing."));

            Directory.CreateDirectory(folder);
            // Serialize GUI/script changes and atomically swap the rule list, even while Dock is running.
            using (var guard = new FileStream(Path.Combine(folder, "icons.lock"), FileMode.OpenOrCreate,
                                               FileAccess.Write, FileShare.None))
            {
                var items = Read();
                var old = items.LastOrDefault(r => Match.Equals(r.Target, target));
                string name = CopyPng(png, old);
                items.RemoveAll(r => Match.Equals(r.Target, target));
                if (name != null || size != 0)
                    items.Add(new IconRule { Target = target, Image = name, Size = size });
                string temp = Path.Combine(folder, Guid.NewGuid().ToString("N") + ".tmp");
                try
                {
                    File.WriteAllText(temp, json.Serialize(items.ToArray()), Utf8);
                    if (File.Exists(file)) File.Replace(temp, file, null);
                    else File.Move(temp, file);
                }
                finally { if (File.Exists(temp)) File.Delete(temp); }
            }
        }
    }
}
