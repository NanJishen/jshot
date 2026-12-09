# Regenerate the Windows icon assets (assets/jshot.ico and assets/jshot.png) from the JShot mark.
# Source of truth: assets/jshot.svg (1000 x 1000 viewBox, color #FFC107). Windows PowerShell cannot
# parse SVG, so the same outlines are listed below as cubic Beziers (SVG arcs already converted).
# If you edit assets/jshot.svg, regenerate this data as well. Uses only System.Drawing.
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing
$amber = [Drawing.ColorTranslator]::FromHtml('#FFC107')
$strokeWidth = 104

# Viewfinder corners: open paths drawn with a 104-unit round-capped stroke.
$strokes = @(
    @{ Start = @(104,334); Segs = @(
        @(104,294,104,254,104,214),
        @(104,156.562,150.562,110,208,110),
        @(250.667,110,293.333,110,336,110)
    ) },
    @{ Start = @(664,110); Segs = @(
        @(706.667,110,749.333,110,792,110),
        @(849.438,110,896,156.562,896,214),
        @(896,254,896,294,896,334)
    ) },
    @{ Start = @(104,666); Segs = @(
        @(104,706,104,746,104,786),
        @(104,843.438,150.562,890,208,890),
        @(250.667,890,293.333,890,336,890)
    ) },
    @{ Start = @(664,890); Segs = @(
        @(706.667,890,749.333,890,792,890),
        @(849.438,890,896,843.438,896,786),
        @(896,746,896,706,896,666)
    ) }
)
# Head and shoulders: closed, filled paths.
$fills = @(
    @{ Start = @(456,248); Segs = @(
        @(486.667,248,517.333,248,548,248),
        @(596,248,622,278,622,318),
        @(622,322.667,622,327.333,622,332),
        @(640,332,658,332,676,332),
        @(712,332,730,356,730,382),
        @(730,410,706,426,682,432),
        @(662,438,650,452,636,480),
        @(610,532,562,568,502,568),
        @(442,568,394,532,368,480),
        @(354,452,342,438,322,432),
        @(298,426,274,410,274,382),
        @(274,356,292,332,328,332),
        @(369.333,332,410.667,332,452,332),
        @(452,326,444,322,434,322),
        @(412,322,404,308,404,292),
        @(404,268,424,248,456,248)
    ) },
    @{ Start = @(430,604); Segs = @(
        @(454,634,478,664,502,694),
        @(526,664,550,634,574,604),
        @(656,626,712,678,728,738),
        @(732,754,720,766,702,766),
        @(568.667,766,435.333,766,302,766),
        @(284,766,272,754,276,738),
        @(292,678,348,626,430,604)
    ) }
)

function New-LogoPath($shape, [bool]$close) {
    $path = New-Object Drawing.Drawing2D.GraphicsPath ([Drawing.Drawing2D.FillMode]::Winding)
    $x = [single]$shape.Start[0]; $y = [single]$shape.Start[1]
    foreach ($s in $shape.Segs) {
        $path.AddBezier($x, $y, [single]$s[0], [single]$s[1], [single]$s[2], [single]$s[3], [single]$s[4], [single]$s[5])
        $x = [single]$s[4]; $y = [single]$s[5]
    }
    if ($close) { $path.CloseFigure() }
    $path
}

$bitmap = New-Object Drawing.Bitmap 1024,1024
$g = [Drawing.Graphics]::FromImage($bitmap)
$g.SmoothingMode = [Drawing.Drawing2D.SmoothingMode]::AntiAlias
try {
    $g.ScaleTransform(1.024, 1.024)   # 1000-unit viewBox -> 1024 px
    $brush = New-Object Drawing.SolidBrush $amber
    $pen = New-Object Drawing.Pen $amber, $strokeWidth
    $pen.StartCap = [Drawing.Drawing2D.LineCap]::Round
    $pen.EndCap = [Drawing.Drawing2D.LineCap]::Round
    $pen.LineJoin = [Drawing.Drawing2D.LineJoin]::Round
    try {
        foreach ($shape in $strokes) {
            $path = New-LogoPath $shape $false
            try { $g.DrawPath($pen, $path) } finally { $path.Dispose() }
        }
        foreach ($shape in $fills) {
            $path = New-LogoPath $shape $true
            try { $g.FillPath($brush, $path) } finally { $path.Dispose() }
        }
    } finally { $pen.Dispose(); $brush.Dispose() }
} finally { $g.Dispose() }

$images = @()
try {
    foreach ($size in @(16,20,24,32,40,48,64,96,128,256)) {
        $scaled = New-Object Drawing.Bitmap $size,$size
        $sg = [Drawing.Graphics]::FromImage($scaled)
        $stream = New-Object IO.MemoryStream
        try {
            $sg.InterpolationMode = [Drawing.Drawing2D.InterpolationMode]::HighQualityBicubic
            $sg.DrawImage($bitmap,0,0,$size,$size)
            $scaled.Save($stream,[Drawing.Imaging.ImageFormat]::Png)
            $images += @{Size=$size;Data=$stream.ToArray()}
            if ($size -eq 256) {
                $scaled.Save("$PSScriptRoot/../assets/jshot.png",[Drawing.Imaging.ImageFormat]::Png)
            }
        } finally { $stream.Dispose();$sg.Dispose();$scaled.Dispose() }
    }
} finally { $bitmap.Dispose() }
$file = [IO.File]::Create("$PSScriptRoot/../assets/jshot.ico")
$writer = New-Object IO.BinaryWriter $file
try {
    $writer.Write([uint16]0);$writer.Write([uint16]1);$writer.Write([uint16]$images.Count)
    $offset = 6+16*$images.Count
    foreach ($image in $images) {
        $sizeByte = $image.Size % 256
        $writer.Write([byte]$sizeByte);$writer.Write([byte]$sizeByte);$writer.Write([uint16]0)
        $writer.Write([uint16]1);$writer.Write([uint16]32)
        $writer.Write([uint32]$image.Data.Length);$writer.Write([uint32]$offset)
        $offset += $image.Data.Length
    }
    foreach ($image in $images) { $writer.Write([byte[]]$image.Data) }
} finally { $writer.Dispose();$file.Dispose() }
Write-Output 'Wrote assets/jshot.ico and assets/jshot.png from the JShot mark. assets/jshot.svg is the hand-maintained vector source.'
