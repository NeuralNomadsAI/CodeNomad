# Packs build.ps1's library and Blood's BloodView into a signed APK, without Gradle (Windows).
# Needs ANDROID_HOME (build-tools 36.0.0, platform 36), JAVA_HOME and ANDROID_NDK_HOME.
# Usage: pwsh -NoProfile -File blood\android\probe\apk.ps1 -Lib <libapp.so> -Out <apk> [-Blood <blood sources>] [-Phone]
# The QR scan needs ZXing's core jar (Apache 2.0), taken from Gradle's cache, where a build of rune-app leaves it.
# -Phone: not debuggable, and signed with a key kept in LOCALAPPDATA, so that an update keeps the pairing. The library
# is the same: native/translated.c, there for an emulator, answers what an arm64 phone answers.
# The probe connects to the address or pairing link in files/address:
#   'http://...' | adb shell "run-as dev.blood.codenomad sh -c 'mkdir -p files; cat > files/address'"
param([Parameter(Mandatory)][string]$Lib, [Parameter(Mandatory)][string]$Out, [string]$Blood = 'R:\cn-blood\blood-fork\carry-030', [switch]$Phone,
    [string]$Zxing = (Get-ChildItem "$HOME\.gradle\caches\modules-2\files-2.1\com.google.zxing\core" -Recurse -Filter core-*.jar | Select-Object -Last 1).FullName)
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
$id = 'dev.blood.codenomad'
$bt = "$env:ANDROID_HOME\build-tools\36.0.0"; $jar = "$env:ANDROID_HOME\platforms\android-36\android.jar"
$w = Join-Path ([IO.Path]::GetTempPath()) "cn-apk-$([Guid]::NewGuid().ToString('N'))"
New-Item -ItemType Directory "$w\classes", "$w\dex", "$w\lib\arm64-v8a" | Out-Null
@"
<manifest xmlns:android="http://schemas.android.com/apk/res/android" package="$id" android:versionCode="3" android:versionName="0.3">
  <uses-sdk android:minSdkVersion="28" android:targetSdkVersion="34"/>
  <uses-permission android:name="android.permission.INTERNET"/>
  <uses-permission android:name="android.permission.CAMERA"/>
  <uses-feature android:name="android.hardware.camera" android:required="false"/>
  <uses-permission android:name="android.permission.POST_NOTIFICATIONS"/>
  <uses-permission android:name="android.permission.FOREGROUND_SERVICE"/>
  <uses-permission android:name="android.permission.FOREGROUND_SERVICE_REMOTE_MESSAGING"/>
  <application android:label="CodeNomad Blood" android:icon="@mipmap/ic_launcher" android:allowBackup="false"
      android:debuggable="$((!$Phone).ToString().ToLower())" android:extractNativeLibs="true">
    <activity android:name=".Scan" android:exported="false" android:screenOrientation="portrait"
        android:theme="@android:style/Theme.Material.NoActionBar.Fullscreen"/>
    <service android:name="org.bloodlang.ui.BloodKeepAlive" android:exported="false" android:foregroundServiceType="remoteMessaging"/>
    <activity android:name=".Main" android:exported="true" android:windowSoftInputMode="adjustResize" android:launchMode="singleTop"
        android:theme="@android:style/Theme.Material.NoActionBar"
        android:configChanges="orientation|screenSize|smallestScreenSize|screenLayout|keyboard|keyboardHidden|uiMode|density">
      <intent-filter><action android:name="android.intent.action.MAIN"/><category android:name="android.intent.category.LAUNCHER"/></intent-filter>
    </activity>
  </application>
</manifest>
"@ | Set-Content "$w\AndroidManifest.xml"
& "$env:JAVA_HOME\bin\javac.exe" -nowarn -d "$w\classes" -classpath "$jar;$Zxing" (Get-ChildItem "$PSScriptRoot\java\*.java").FullName (Get-ChildItem "$Blood\pkg\ui\android\java\org\bloodlang\ui\*.java").FullName
& "$bt\d8.bat" --min-api 28 --lib $jar --output "$w\dex" (Get-ChildItem "$w\classes" -Recurse -Filter *.class).FullName $Zxing
& "$bt\aapt2.exe" compile --dir "$PSScriptRoot\res" -o "$w\res.zip"
& "$bt\aapt2.exe" link -o "$w\base.apk" --manifest "$w\AndroidManifest.xml" -I $jar "$w\res.zip"
Copy-Item $Lib "$w\lib\arm64-v8a\libapp.so"
& "$env:ANDROID_NDK_HOME\toolchains\llvm\prebuilt\windows-x86_64\bin\llvm-strip.exe" "$w\lib\arm64-v8a\libapp.so"
Copy-Item "$w\dex\*.dex" $w
Push-Location $w; & "$env:JAVA_HOME\bin\jar.exe" uf base.apk (Get-ChildItem *.dex).Name lib/arm64-v8a/libapp.so; Pop-Location
& "$bt\zipalign.exe" -f -P 16 4 "$w\base.apk" "$w\aligned.apk"
# Kept, so that an update keeps the application's data.
$key = if ($Phone) { "$env:LOCALAPPDATA\cn-blood\phone.keystore" } else { Join-Path (Split-Path $Out) 'debug.keystore' }
New-Item -ItemType Directory -Force (Split-Path $key) | Out-Null
if (!(Test-Path $key)) { & "$env:JAVA_HOME\bin\keytool.exe" -genkeypair -keystore $key -storepass android -keypass android -alias debug -keyalg RSA -validity 10000 -dname CN=blood-probe | Out-Null }
& "$bt\apksigner.bat" sign --ks $key --ks-pass pass:android --out $Out "$w\aligned.apk"
Remove-Item -Recurse -Force $w
"{0} {1:n1} MB" -f $Out, ((Get-Item $Out).Length / 1MB)
