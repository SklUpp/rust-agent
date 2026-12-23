package dev.aragent.benchmark

import androidx.baselineprofile.BaselineProfileRule
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.uiautomator.By
import androidx.test.uiautomator.Until
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith

/**
 * Generates `app/src/main/baseline-prof.txt` from a cold start plus the first
 * chat-surface interaction. Run through
 * `./gradlew :benchmark:generateBenchmarkBaselineProfile -PbaselineProfile=true`
 * on an API 29+ device with the native libraries staged like the APK workflow.
 */
@RunWith(AndroidJUnit4::class)
class BaselineProfileGenerator {
    @get:Rule
    val rule = BaselineProfileRule()

    @Test
    fun startupAndChat() {
        rule.collect(packageName = TARGET_PACKAGE) {
            pressHome()
            startActivityAndWait()
            device.wait(Until.hasObject(By.textContains("Chat")), 10_000)
            device.waitForIdle(2_000)
        }
    }
}
