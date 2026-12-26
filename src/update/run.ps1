function StartTransfer($url,$limit) {
    $script:http=[Net.Http.HttpClient]::new()
    $http.DefaultRequestHeaders.UserAgent.ParseAdd('MacDock/'+$env:MD_VERSION)
    $script:buffer=[byte[]]::new(65536)
    $script:data=[IO.MemoryStream]::new()
    $script:limit=$limit
    $script:phase='headers'
    $script:task=$http.GetAsync($url,[Net.Http.HttpCompletionOption]::ResponseHeadersRead)
    $script:lastData=[DateTime]::UtcNow
    $timer.Start()
}
function EndTransfer {
    $timer.Stop()
    foreach ($resource in @($stream,$response,$data,$http)) {
        if ($resource) {$resource.Dispose()}
    }
}
function FailTransfer {
    EndTransfer
    if (!$window.IsVisible) {$window.Close();return}
    $script:mode='retry'
    SetProgress 0 ''
    SetPanel (L 'Update unavailable' '暂时无法更新') (L 'Check your connection and folder permissions.' '请检查网络连接及目录写入权限。') (L 'Retry' '重试') (L 'Close' '关闭')
    $ui.Section.Text=L 'Your installed version is unchanged' '当前版本未更改'
    $ui.Notes.Text=if ($_.Exception.Message -eq 'SHA-256') { L 'Package integrity check failed. Nothing was installed.' '安装包不完整或校验不一致，已停止安装。' } else { $_.Exception.Message }
}
function BeginCheck {
    $script:mode='check'
    $ui.Section.Text=L 'Stable releases' '正式版本'
    $ui.Notes.Text=L 'Only stable releases from Yuniuy/MacDock are checked. You choose when to download and restart.' '仅检查 Yuniuy/MacDock 的正式版本。下载和重启前都会等待你的确认。'
    $ui.Version.Text='MacDock   '+$env:MD_VERSION
    SetPanel (L 'Checking for updates…' '正在检查更新…') 'GitHub Releases' '' (L 'Cancel' '取消')
    StartTransfer 'https://api.github.com/repos/Yuniuy/MacDock/releases/latest' 1MB
}
function FinishTransfer {
    $bytes=$data.ToArray()
    EndTransfer
    if ($mode -eq 'check') {
        $release=[Text.Encoding]::UTF8.GetString($bytes) | ConvertFrom-Json
        $script:pkg=SelectPackage $release $env:MD_VERSION
        if (!$pkg) {
            if (!$manual) {$window.Close();return}
            SetPanel (L 'Up to date' '已是最新版本') 'GitHub Releases' '' (L 'Done' '完成')
            SetProgress 1 '100%'
            return
        }
        $notice=[IO.Path]::Combine($env:MD_STATE,'update-notice.txt')
        if (!$manual -and [IO.File]::Exists($notice) -and [IO.File]::ReadAllText($notice) -ceq $pkg.tag) {$window.Close();return}
        ShowRelease $release $pkg
        $script:mode='offer'
        if (!$window.IsVisible) {Notify}
        try {[IO.File]::WriteAllText($notice,$pkg.tag)} catch {}
    } else {
        CheckHash $bytes $pkg
        $script:verified=$bytes
        $script:mode='ready'
        SetProgress 1 '100%'
        SetPanel (L 'Ready to install' '可以安装了') (L 'SHA-256 verified · Settings retained' 'SHA-256 校验通过 · 保留原有设置') (L 'Install and restart' '安装并重启') (L 'Cancel' '取消')
    }
}
function ReadTransfer {
    if ([DateTime]::UtcNow -gt $lastData.AddSeconds(45)) {throw 'Transfer timed out'}
    for ($i=0;$i -lt 16 -and $task.IsCompleted;$i++) {
        $result=$task.GetAwaiter().GetResult()
        $script:lastData=[DateTime]::UtcNow
        if ($phase -eq 'headers') {
            $script:response=$result
            if ([int]$response.StatusCode -ne 200 -or $response.RequestMessage.RequestUri.Scheme -ne 'https' -or
                $response.Content.Headers.ContentLength -gt $limit) {throw 'Invalid HTTPS response'}
            $script:stream=$response.Content.ReadAsStreamAsync().GetAwaiter().GetResult()
            $script:phase='body'
        } elseif ($result -eq 0) {
            FinishTransfer
            return
        } else {
            if ($data.Length+$result -gt $limit) {throw 'Size limit'}
            $data.Write($buffer,0,$result)
            if ($mode -eq 'download') {
                $p=$data.Length/$limit
                SetProgress $p ('{0:N1} / {1:N1} MB   {2:P0}' -f ($data.Length/1MB),($limit/1MB),$p)
            }
        }
        $script:task=$stream.ReadAsync($buffer,0,$buffer.Length)
    }
}
function Install {
    $exe=$env:MD_EXE
    $root=[IO.Path]::GetDirectoryName($exe)
    if ([IO.Path]::GetFileName($exe) -ne 'macdock.exe' -or $parent.HasExited) {throw 'Reopen MacDock from its portable folder.'}
    CheckFolder $root
    $stage=[IO.Path]::Combine($root,'.macdock-'+[guid]::NewGuid().ToString('N'))
    $keep=$false
    try {
        $files=StageZip $verified $pkg $stage
        if ($script:RequirePublisher) { AssertBundle $stage }
        $script:mode='install'
        $ui.Go.IsEnabled=$false
        $ui.Later.IsEnabled=$false
        $ui.Heading.Text=L 'Restarting…' '正在重启…'
        $window.UpdateLayout()
        [Console]::WriteLine('MD_READY')
        [Console]::Out.Flush()
        if (!$parent.WaitForExit(20000)) {throw 'MacDock did not exit'}
        try {
            ReplaceFiles $root $stage $files {
                if ($script:RequirePublisher) { AssertBundle $root }
                $start=[Diagnostics.ProcessStartInfo]::new($exe)
                $start.UseShellExecute=$false
                $start.WorkingDirectory=$root
                $app=[Diagnostics.Process]::Start($start)
                if (!$app -or $app.WaitForExit(3000)) {throw 'Startup failed'}
            }
        } catch {
            $keep=$_.Exception.Message -eq 'RESTORE'
            if (!$keep) {
                try {[void][Diagnostics.Process]::Start($exe)} catch {}
            }
            $info=if ($keep) { (L 'Recovery files: ' '请保留此恢复目录：')+$stage } else { L 'Installation failed. Previous files restored.' '安装未完成，已恢复原文件。' }
            [void][Windows.MessageBox]::Show($info,'MacDock')
        }
        $window.Close()
    } finally {
        if (!$keep -and [IO.Directory]::Exists($stage)) {
            try {[IO.Directory]::Delete($stage,$true)} catch {}
        }
    }
}
function BuildUI {
    $script:window=NewPanel
    $script:ui=@{}
    foreach ($key in 'Heading','Version','Section','Notes','Status','Amount','Fill','Go','Later') {$ui[$key]=$window.FindName($key)}
    $window.Title=L 'MacDock Update' 'MacDock 软件更新'
}
# START UPDATER
$manual=$env:MD_MANUAL -eq '1'
$parent=[Diagnostics.Process]::GetProcessById([int]$env:MD_PARENT)
if ($script:RequirePublisher) {
    if ($parent.MainModule.FileName -ne $env:MD_EXE -or [IO.Path]::GetFileName($env:MD_EXE) -ne 'macdock.exe') {throw 'Unexpected parent'}
    AssertPublisher $env:MD_EXE
    AssertPublisher $PSCommandPath
}
BuildUI
$timer=[Windows.Threading.DispatcherTimer]::new()
$timer.Interval=[TimeSpan]::FromMilliseconds(40)
$timer.Add_Tick({try {ReadTransfer} catch {FailTransfer}})
$watch=[Windows.Threading.DispatcherTimer]::new()
$watch.Interval=[TimeSpan]::FromSeconds(1)
$watch.Add_Tick({if ($parent.HasExited) {$window.Close()}})
$watch.Start()
$window.Add_Closed({EndTransfer;$watch.Stop();[Windows.Threading.Dispatcher]::CurrentDispatcher.InvokeShutdown()})
$ui.Later.Add_Click({$window.Close()})
$ui.Go.Add_Click({
    try {
        switch ($mode) {
            'offer' {
                $script:mode='download'
                SetPanel (L 'Downloading…' '正在下载更新…') 'GitHub Releases' '' (L 'Cancel' '取消')
                StartTransfer $pkg.url $pkg.size
            }
            'ready' {Install}
            'retry' {$ui.Go.IsEnabled=$true;BeginCheck}
        }
    } catch {
        $ui.Go.IsEnabled=$true
        $ui.Later.IsEnabled=$true
        FailTransfer
    }
})
if ($manual) {$window.Show()}
try {BeginCheck} catch {FailTransfer}
if (!([Windows.Threading.Dispatcher]::CurrentDispatcher.HasShutdownStarted)) {[Windows.Threading.Dispatcher]::Run()}
