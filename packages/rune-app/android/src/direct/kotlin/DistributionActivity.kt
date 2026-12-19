package ai.neuralnomads.codenomad.rune

import android.content.Intent
import android.os.Bundle
import dev.rune.RuneActivity

abstract class DistributionActivity : RuneActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        ApkInstaller.onCreate(this)
    }

    override fun onResume() {
        super.onResume()
        ApkInstaller.onResume(this)
    }

    override fun onPause() {
        ApkInstaller.onPause(this)
        super.onPause()
    }

    @Suppress("DEPRECATION")
    @Deprecated("Matches RuneActivity.onActivityResult")
    override fun onActivityResult(requestCode: Int, resultCode: Int, data: Intent?) {
        if (requestCode == ApkInstaller.REQUEST_CODE) {
            ApkInstaller.onInstallResult(resultCode)
        } else {
            super.onActivityResult(requestCode, resultCode, data)
        }
    }

    override fun onDestroy() {
        ApkInstaller.onDestroy(this)
        super.onDestroy()
    }
}
