package ru.neun.mail

import android.os.Bundle
import android.webkit.JavascriptInterface
import android.webkit.WebView
import androidx.activity.OnBackPressedCallback
import androidx.activity.enableEdgeToEdge
import androidx.core.view.ViewCompat
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat

class MainActivity : TauriActivity() {
    private var appWebView: WebView? = null

    private inner class SystemBarBridge {
        @JavascriptInterface
        fun setDarkTheme(dark: Boolean) {
            runOnUiThread {
                val activityWindow = this@MainActivity.window
                WindowCompat.getInsetsController(activityWindow, activityWindow.decorView).apply {
                    isAppearanceLightStatusBars = !dark
                    isAppearanceLightNavigationBars = !dark
                }
            }
        }

        @JavascriptInterface
        fun requestStatusBarInset() {
            val decor = this@MainActivity.window.decorView
            val applyInset = Runnable {
                val topPx = ViewCompat.getRootWindowInsets(decor)
                    ?.getInsets(WindowInsetsCompat.Type.statusBars())?.top ?: 0
                val cssPx = topPx / decor.resources.displayMetrics.density
                appWebView?.evaluateJavascript(
                    "document.documentElement.style.setProperty('--neun-status-inset','${cssPx}px')",
                    null
                )
            }
            // WindowInsets may lag one frame after rotation; apply after layout
            // and once more after the system-bar transition settles.
            decor.post(applyInset)
            decor.postDelayed(applyInset, 300)
        }
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        enableEdgeToEdge()
        super.onCreate(savedInstanceState)
        onBackPressedDispatcher.addCallback(this, object : OnBackPressedCallback(true) {
            override fun handleOnBackPressed() {
                val webView = appWebView
                if (webView == null) {
                    moveTaskToBack(true)
                    return
                }
                webView.evaluateJavascript(
                    "(function(){try{return window.__neunHandleBack ? window.__neunHandleBack() === true : false}catch(e){return false}})()"
                ) { result ->
                    if (result == "true") {
                        return@evaluateJavascript
                    }
                    // Root screen: keep the task and mailbox state alive instead
                    // of finishing the only Activity. Recents can still close it.
                    if (!moveTaskToBack(true)) {
                        finish()
                    }
                }
            }
        })
    }

    override fun onWebViewCreate(webView: WebView) {
        appWebView = webView
        webView.addJavascriptInterface(SystemBarBridge(), "__neunSystemBars")
    }
}
