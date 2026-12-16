package com.autoheal.app

import android.os.Bundle
import android.view.View
import android.webkit.WebView
import androidx.activity.enableEdgeToEdge
import androidx.core.graphics.Insets
import androidx.core.view.ViewCompat
import androidx.core.view.WindowInsetsCompat
import kotlin.math.roundToInt

class MainActivity : TauriActivity() {
  override fun onCreate(savedInstanceState: Bundle?) {
    enableEdgeToEdge()
    super.onCreate(savedInstanceState)
    // Edge to edge, the keyboard covers the page (Android 15+ hid the chat box under it): the page ends above the
    // keyboard instead, the same on every version, and the web view never sees the keyboard's inset a second time.
    ViewCompat.setOnApplyWindowInsetsListener(findViewById<View>(android.R.id.content)) { v, insets ->
      v.setPadding(0, 0, 0, insets.getInsets(WindowInsetsCompat.Type.ime()).bottom)
      WindowInsetsCompat.Builder(insets).setInsets(WindowInsetsCompat.Type.ime(), Insets.NONE).build()
    }
  }

  // The system font size, damped by half (1.35 reads as 1.18): the full scale wrapped the chat every three words (issue #47).
  override fun onWebViewCreate(webView: WebView) {
    webView.settings.textZoom = (100 + (resources.configuration.fontScale - 1f) * 50).roundToInt()
  }
}
