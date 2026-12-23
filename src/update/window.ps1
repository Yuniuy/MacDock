# Release text is assigned to TextBlock.Text, never parsed as markup.
function NewPanel {
    [Windows.Markup.XamlReader]::Parse(@'
<Window xmlns='http://schemas.microsoft.com/winfx/2006/xaml/presentation'
 Title='MacDock' Width='516' Height='494' WindowStartupLocation='CenterScreen'
 Background='#F4F6FA' Foreground='#14213A' FontFamily='Segoe UI, Microsoft YaHei UI'
 ResizeMode='CanMinimize' UseLayoutRounding='True'>
 <Grid Margin='26,22,26,22'>
 <Grid.Resources>
  <Style TargetType='Button'>
   <Setter Property='Padding' Value='20,8'/><Setter Property='Height' Value='38'/>
   <Setter Property='Cursor' Value='Hand'/><Setter Property='FontWeight' Value='SemiBold'/>
   <Setter Property='FontSize' Value='13'/><Setter Property='Background' Value='#E4E9F2'/>
   <Setter Property='Template'><Setter.Value><ControlTemplate TargetType='Button'>
    <Border Name='Plate' CornerRadius='9' Padding='{TemplateBinding Padding}' Background='{TemplateBinding Background}'>
     <ContentPresenter VerticalAlignment='Center' HorizontalAlignment='Center'/>
    </Border>
    <ControlTemplate.Triggers>
     <Trigger Property='IsMouseOver' Value='True'><Setter TargetName='Plate' Property='Opacity' Value='0.84'/></Trigger>
     <Trigger Property='IsPressed' Value='True'><Setter TargetName='Plate' Property='Opacity' Value='0.68'/></Trigger>
     <Trigger Property='IsEnabled' Value='False'><Setter TargetName='Plate' Property='Opacity' Value='0.5'/></Trigger>
    </ControlTemplate.Triggers>
   </ControlTemplate></Setter.Value></Setter>
  </Style>
 </Grid.Resources>
  <Grid.RowDefinitions><RowDefinition Height='82'/><RowDefinition/><RowDefinition Height='68'/><RowDefinition Height='38'/></Grid.RowDefinitions>
  <StackPanel Orientation='Horizontal'>
   <Border CornerRadius='16' Width='60' Height='60' VerticalAlignment='Top'>
    <Border.Background><LinearGradientBrush StartPoint='0,0' EndPoint='1,1'>
     <GradientStop Color='#45B5FF' Offset='0'/><GradientStop Color='#264AD8' Offset='1'/>
    </LinearGradientBrush></Border.Background>
    <Canvas Width='60' Height='60'>
     <Path Data='M30 12 V35 M21 26 L30 35 L39 26' Stroke='White' StrokeThickness='3.2' StrokeLineJoin='Round' StrokeStartLineCap='Round' StrokeEndLineCap='Round'/>
     <Rectangle Canvas.Left='13' Canvas.Top='41' Width='34' Height='6' RadiusX='3' RadiusY='3' Fill='#AAFFFFFF'/>
    </Canvas>
   </Border>
   <StackPanel Margin='16,0,0,0'>
    <TextBlock Name='Heading' FontSize='22' FontWeight='SemiBold'/>
    <TextBlock Name='Version' Margin='0,6,0,0' FontSize='13' Foreground='#51617A'/>
   </StackPanel>
  </StackPanel>
  <Border Grid.Row='1' Background='White' CornerRadius='14' BorderBrush='#DDE3EE' BorderThickness='1' Padding='18,14'>
   <DockPanel>
    <TextBlock Name='Section' DockPanel.Dock='Top' FontWeight='SemiBold' FontSize='14' Margin='0,0,0,9'/>
    <ScrollViewer VerticalScrollBarVisibility='Auto' HorizontalScrollBarVisibility='Disabled'>
     <TextBlock Name='Notes' TextWrapping='Wrap' LineHeight='22' FontSize='13' Foreground='#344661' Margin='0,0,8,0'/>
    </ScrollViewer>
   </DockPanel>
  </Border>
  <StackPanel Grid.Row='2' Margin='0,13,0,0'>
   <DockPanel><TextBlock Name='Amount' DockPanel.Dock='Right' FontWeight='SemiBold' Foreground='#205FD5'/>
   <TextBlock Name='Status' Foreground='#445670' TextTrimming='CharacterEllipsis'/></DockPanel>
   <Border Height='6' Margin='0,9,0,0' Background='#DFE5F0' CornerRadius='3'>
    <Border Name='Fill' Width='0' HorizontalAlignment='Left' CornerRadius='3' Background='#2563EB'/>
   </Border>
  </StackPanel>
  <DockPanel Grid.Row='3'>
   <Button Name='Go' DockPanel.Dock='Right' Background='#2261DD' Foreground='White'/>
   <Button Name='Later' DockPanel.Dock='Right' Margin='0,0,10,0'/>
   <TextBlock Text='GitHub · Yuniuy/MacDock' Foreground='#61728A' VerticalAlignment='Center'/>
  </DockPanel>
 </Grid>
</Window>
'@)
}
function SetPanel($title,$status,$button,$later) {
    $ui.Heading.Text=$title
    $ui.Status.Text=$status
    $ui.Later.Content=$later
    $ui.Go.Content=$button
    $ui.Go.Visibility=if ($button) {'Visible'} else {'Collapsed'}
}
function SetProgress($n,$text) {
    $ui.Fill.Width=448*[Math]::Min(1,[double]$n)
    $ui.Amount.Text=$text
}

function NewNotice {
    $card=[Windows.Markup.XamlReader]::Parse(@'
<Window xmlns='http://schemas.microsoft.com/winfx/2006/xaml/presentation'
 WindowStyle='None' AllowsTransparency='True' Background='Transparent'
 Width='354' Height='144' Topmost='True' ShowActivated='False' ShowInTaskbar='False'
 ResizeMode='NoResize' FontFamily='Segoe UI, Microsoft YaHei UI' Foreground='#162039'>
 <Border Background='#FAF8FAFF' CornerRadius='16' BorderThickness='1' BorderBrush='#CBDAF1' Padding='18,14'>
  <StackPanel>
   <StackPanel Orientation='Horizontal'>
    <Border Background='#2864DA' CornerRadius='9' Width='32' Height='32'>
     <TextBlock Text='&#xE896;' FontFamily='Segoe MDL2 Assets' FontSize='17' Foreground='White' VerticalAlignment='Center' HorizontalAlignment='Center'/>
    </Border>
    <TextBlock Name='NoticeTitle' FontWeight='SemiBold' FontSize='16' Margin='10,0,0,0' VerticalAlignment='Center'/>
   </StackPanel>
   <TextBlock Name='NoticeLine' FontSize='12' Margin='0,10,0,12' Foreground='#43516B'/>
   <UniformGrid Columns='2'>
    <Button Name='Dismiss' Background='#E4EAF4' BorderThickness='0' Cursor='Hand' Height='32' Margin='0,0,5,0'/>
    <Button Name='View' Background='#2261DD' Foreground='White' BorderThickness='0' Cursor='Hand' Height='32' Margin='5,0,0,0'/>
   </UniformGrid>
  </StackPanel>
 </Border>
</Window>
'@)
    $area=[Windows.SystemParameters]::WorkArea
    $card.Left=$area.Right-$card.Width-16
    $card.Top=$area.Bottom-$card.Height-16
    $card.FindName('NoticeTitle').Text='MacDock '+$pkg.tag+(L ' is available' ' 已发布')
    $card.FindName('NoticeLine').Text=(L 'Stable release' '稳定版')+('  ·  {0:N1} MB  ·  GitHub' -f ($pkg.size/1MB))
    $card.FindName('Dismiss').Content=L 'Later' '稍后'
    $card.FindName('View').Content=L 'View update' '查看更新'
    $card
}
function Notify {
    $script:noticeWindow=NewNotice
    $script:expiry=[Windows.Threading.DispatcherTimer]::new()
    $expiry.Interval=[TimeSpan]::FromSeconds(25)
    $expiry.Add_Tick({$noticeWindow.Close()})
    $noticeWindow.FindName('View').Add_Click({$window.Show();$noticeWindow.Close();[void]$window.Activate()})
    $noticeWindow.FindName('Dismiss').Add_Click({$noticeWindow.Close()})
    $noticeWindow.Add_Closed({$expiry.Stop();if (!$window.IsVisible) {$window.Close()}})
    $noticeWindow.Show()
    $expiry.Start()
}

function ShowRelease($release,$pkg) {
    $ui.Section.Text=L 'What is new' '本次更新'
    $ui.Version.Text='MacDock   '+$env:MD_VERSION+'   →   '+$pkg.tag+'     ·     Windows x64'
    $body=([string]$release.body -replace '\r','') -split '(?m)^## 简体中文\s*$'
    $text=if ($env:MD_ZH -eq '1' -and $body.Count -gt 1) {$body[1]} else {$body[0] -replace '(?s)^.*?## English',''}
    $text=$text -replace '(?m)^---\s*$','' -replace '(?m)^#+ +','' -replace '\*\*','' -replace '\[([^\]]+)\]\([^)]+\)','$1'
    $ui.Notes.Text=$text.Trim()
    if (!$ui.Notes.Text) {$ui.Notes.Text=[string]$release.name}
    SetProgress 0 ('{0:N1} MB' -f ($pkg.size/1MB))
    SetPanel (L 'Update available' '发现新版本') (L 'Portable edition · Stable' '便携版 · 稳定通道') (L 'Download' '下载更新') (L 'Later' '稍后')
}
