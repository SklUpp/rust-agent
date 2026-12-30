package dev.aragent.core.ui

import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.graphics.vector.PathBuilder
import androidx.compose.ui.graphics.vector.path
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.StrokeJoin
import androidx.compose.ui.unit.dp

/**
 * Material icons that are not shipped by `androidx.compose.material:material-icons-core`.
 *
 * The path commands below are extracted verbatim from the compiled extended icon
 * classes, so rendering matches `Icons.*` while the app no longer links that artifact.
 * Custom metric glyphs (arrows, clock, disk) are stroke-based via
 * [aragentStrokeIcon] instead; [aragentIcon] remains the filled path for
 * extracted Material icons and the filled bolt.
 */
object AragentIcons {
    object AutoMirrored {
        object Filled {
            val Chat: ImageVector by lazy {
                aragentIcon("AutoMirrored.Filled.Chat", autoMirror = true) {
                    moveTo(20.0f, 2.0f)
                    lineTo(4.0f, 2.0f)
                    curveToRelative(-1.1f, 0.0f, -1.99f, 0.9f, -1.99f, 2.0f)
                    lineTo(2.0f, 22.0f)
                    lineToRelative(4.0f, -4.0f)
                    horizontalLineToRelative(14.0f)
                    curveToRelative(1.1f, 0.0f, 2.0f, -0.9f, 2.0f, -2.0f)
                    lineTo(22.0f, 4.0f)
                    curveToRelative(0.0f, -1.1f, -0.9f, -2.0f, -2.0f, -2.0f)
                    close()
                    moveTo(6.0f, 9.0f)
                    horizontalLineToRelative(12.0f)
                    verticalLineToRelative(2.0f)
                    lineTo(6.0f, 11.0f)
                    lineTo(6.0f, 9.0f)
                    close()
                    moveTo(14.0f, 14.0f)
                    lineTo(6.0f, 14.0f)
                    verticalLineToRelative(-2.0f)
                    horizontalLineToRelative(8.0f)
                    verticalLineToRelative(2.0f)
                    close()
                    moveTo(18.0f, 8.0f)
                    lineTo(6.0f, 8.0f)
                    lineTo(6.0f, 6.0f)
                    horizontalLineToRelative(12.0f)
                    verticalLineToRelative(2.0f)
                    close()
                }
            }
        }
        object Outlined {
            val Chat: ImageVector by lazy {
                aragentIcon("AutoMirrored.Outlined.Chat", autoMirror = true) {
                    moveTo(4.0f, 4.0f)
                    horizontalLineToRelative(16.0f)
                    verticalLineToRelative(12.0f)
                    lineTo(5.17f, 16.0f)
                    lineTo(4.0f, 17.17f)
                    lineTo(4.0f, 4.0f)
                    moveToRelative(0.0f, -2.0f)
                    curveToRelative(-1.1f, 0.0f, -1.99f, 0.9f, -1.99f, 2.0f)
                    lineTo(2.0f, 22.0f)
                    lineToRelative(4.0f, -4.0f)
                    horizontalLineToRelative(14.0f)
                    curveToRelative(1.1f, 0.0f, 2.0f, -0.9f, 2.0f, -2.0f)
                    lineTo(22.0f, 4.0f)
                    curveToRelative(0.0f, -1.1f, -0.9f, -2.0f, -2.0f, -2.0f)
                    lineTo(4.0f, 2.0f)
                    close()
                    moveTo(6.0f, 12.0f)
                    horizontalLineToRelative(8.0f)
                    verticalLineToRelative(2.0f)
                    lineTo(6.0f, 14.0f)
                    verticalLineToRelative(-2.0f)
                    close()
                    moveTo(6.0f, 9.0f)
                    horizontalLineToRelative(12.0f)
                    verticalLineToRelative(2.0f)
                    lineTo(6.0f, 11.0f)
                    lineTo(6.0f, 9.0f)
                    close()
                    moveTo(6.0f, 6.0f)
                    horizontalLineToRelative(12.0f)
                    verticalLineToRelative(2.0f)
                    lineTo(6.0f, 8.0f)
                    lineTo(6.0f, 6.0f)
                    close()
                }
            }

            val OpenInNew: ImageVector by lazy {
                aragentIcon("AutoMirrored.Outlined.OpenInNew", autoMirror = true) {
                    moveTo(19.0f, 19.0f)
                    horizontalLineTo(5.0f)
                    verticalLineTo(5.0f)
                    horizontalLineToRelative(7.0f)
                    verticalLineTo(3.0f)
                    horizontalLineTo(5.0f)
                    curveToRelative(-1.11f, 0.0f, -2.0f, 0.9f, -2.0f, 2.0f)
                    verticalLineToRelative(14.0f)
                    curveToRelative(0.0f, 1.1f, 0.89f, 2.0f, 2.0f, 2.0f)
                    horizontalLineToRelative(14.0f)
                    curveToRelative(1.1f, 0.0f, 2.0f, -0.9f, 2.0f, -2.0f)
                    verticalLineToRelative(-7.0f)
                    horizontalLineToRelative(-2.0f)
                    verticalLineToRelative(7.0f)
                    close()
                    moveTo(14.0f, 3.0f)
                    verticalLineToRelative(2.0f)
                    horizontalLineToRelative(3.59f)
                    lineToRelative(-9.83f, 9.83f)
                    lineToRelative(1.41f, 1.41f)
                    lineTo(19.0f, 6.41f)
                    verticalLineTo(10.0f)
                    horizontalLineToRelative(2.0f)
                    verticalLineTo(3.0f)
                    horizontalLineToRelative(-7.0f)
                    close()
                }
            }
        }
        object Rounded {
            val Chat: ImageVector by lazy {
                aragentIcon("AutoMirrored.Rounded.Chat", autoMirror = true) {
                    moveTo(20.0f, 2.0f)
                    lineTo(4.0f, 2.0f)
                    curveToRelative(-1.1f, 0.0f, -1.99f, 0.9f, -1.99f, 2.0f)
                    lineTo(2.0f, 22.0f)
                    lineToRelative(4.0f, -4.0f)
                    horizontalLineToRelative(14.0f)
                    curveToRelative(1.1f, 0.0f, 2.0f, -0.9f, 2.0f, -2.0f)
                    lineTo(22.0f, 4.0f)
                    curveToRelative(0.0f, -1.1f, -0.9f, -2.0f, -2.0f, -2.0f)
                    close()
                    moveTo(7.0f, 9.0f)
                    horizontalLineToRelative(10.0f)
                    curveToRelative(0.55f, 0.0f, 1.0f, 0.45f, 1.0f, 1.0f)
                    reflectiveCurveToRelative(-0.45f, 1.0f, -1.0f, 1.0f)
                    lineTo(7.0f, 11.0f)
                    curveToRelative(-0.55f, 0.0f, -1.0f, -0.45f, -1.0f, -1.0f)
                    reflectiveCurveToRelative(0.45f, -1.0f, 1.0f, -1.0f)
                    close()
                    moveTo(13.0f, 14.0f)
                    lineTo(7.0f, 14.0f)
                    curveToRelative(-0.55f, 0.0f, -1.0f, -0.45f, -1.0f, -1.0f)
                    reflectiveCurveToRelative(0.45f, -1.0f, 1.0f, -1.0f)
                    horizontalLineToRelative(6.0f)
                    curveToRelative(0.55f, 0.0f, 1.0f, 0.45f, 1.0f, 1.0f)
                    reflectiveCurveToRelative(-0.45f, 1.0f, -1.0f, 1.0f)
                    close()
                    moveTo(17.0f, 8.0f)
                    lineTo(7.0f, 8.0f)
                    curveToRelative(-0.55f, 0.0f, -1.0f, -0.45f, -1.0f, -1.0f)
                    reflectiveCurveToRelative(0.45f, -1.0f, 1.0f, -1.0f)
                    horizontalLineToRelative(10.0f)
                    curveToRelative(0.55f, 0.0f, 1.0f, 0.45f, 1.0f, 1.0f)
                    reflectiveCurveToRelative(-0.45f, 1.0f, -1.0f, 1.0f)
                    close()
                }
            }
        }
    }

    object Filled {
        val Folder: ImageVector by lazy {
            aragentIcon("Filled.Folder") {
                moveTo(10.0f, 4.0f)
                horizontalLineTo(4.0f)
                curveToRelative(-1.1f, 0.0f, -1.99f, 0.9f, -1.99f, 2.0f)
                lineTo(2.0f, 18.0f)
                curveToRelative(0.0f, 1.1f, 0.9f, 2.0f, 2.0f, 2.0f)
                horizontalLineToRelative(16.0f)
                curveToRelative(1.1f, 0.0f, 2.0f, -0.9f, 2.0f, -2.0f)
                verticalLineTo(8.0f)
                curveToRelative(0.0f, -1.1f, -0.9f, -2.0f, -2.0f, -2.0f)
                horizontalLineToRelative(-8.0f)
                lineToRelative(-2.0f, -2.0f)
                close()
            }
        }

        val History: ImageVector by lazy {
            aragentIcon("Filled.History") {
                moveTo(13.0f, 3.0f)
                curveToRelative(-4.97f, 0.0f, -9.0f, 4.03f, -9.0f, 9.0f)
                lineTo(1.0f, 12.0f)
                lineToRelative(3.89f, 3.89f)
                lineToRelative(0.07f, 0.14f)
                lineTo(9.0f, 12.0f)
                lineTo(6.0f, 12.0f)
                curveToRelative(0.0f, -3.87f, 3.13f, -7.0f, 7.0f, -7.0f)
                reflectiveCurveToRelative(7.0f, 3.13f, 7.0f, 7.0f)
                reflectiveCurveToRelative(-3.13f, 7.0f, -7.0f, 7.0f)
                curveToRelative(-1.93f, 0.0f, -3.68f, -0.79f, -4.94f, -2.06f)
                lineToRelative(-1.42f, 1.42f)
                curveTo(8.27f, 19.99f, 10.51f, 21.0f, 13.0f, 21.0f)
                curveToRelative(4.97f, 0.0f, 9.0f, -4.03f, 9.0f, -9.0f)
                reflectiveCurveToRelative(-4.03f, -9.0f, -9.0f, -9.0f)
                close()
                moveTo(12.0f, 8.0f)
                verticalLineToRelative(5.0f)
                lineToRelative(4.28f, 2.54f)
                lineToRelative(0.72f, -1.21f)
                lineToRelative(-3.5f, -2.08f)
                lineTo(13.5f, 8.0f)
                lineTo(12.0f, 8.0f)
                close()
            }
        }

        val Router: ImageVector by lazy {
            aragentIcon("Filled.Router") {
                moveTo(20.2f, 5.9f)
                lineToRelative(0.8f, -0.8f)
                curveTo(19.6f, 3.7f, 17.8f, 3.0f, 16.0f, 3.0f)
                reflectiveCurveToRelative(-3.6f, 0.7f, -5.0f, 2.1f)
                lineToRelative(0.8f, 0.8f)
                curveTo(13.0f, 4.8f, 14.5f, 4.2f, 16.0f, 4.2f)
                reflectiveCurveToRelative(3.0f, 0.6f, 4.2f, 1.7f)
                close()
                moveTo(19.3f, 6.7f)
                curveToRelative(-0.9f, -0.9f, -2.1f, -1.4f, -3.3f, -1.4f)
                reflectiveCurveToRelative(-2.4f, 0.5f, -3.3f, 1.4f)
                lineToRelative(0.8f, 0.8f)
                curveToRelative(0.7f, -0.7f, 1.6f, -1.0f, 2.5f, -1.0f)
                curveToRelative(0.9f, 0.0f, 1.8f, 0.3f, 2.5f, 1.0f)
                lineToRelative(0.8f, -0.8f)
                close()
                moveTo(19.0f, 13.0f)
                horizontalLineToRelative(-2.0f)
                lineTo(17.0f, 9.0f)
                horizontalLineToRelative(-2.0f)
                verticalLineToRelative(4.0f)
                lineTo(5.0f, 13.0f)
                curveToRelative(-1.1f, 0.0f, -2.0f, 0.9f, -2.0f, 2.0f)
                verticalLineToRelative(4.0f)
                curveToRelative(0.0f, 1.1f, 0.9f, 2.0f, 2.0f, 2.0f)
                horizontalLineToRelative(14.0f)
                curveToRelative(1.1f, 0.0f, 2.0f, -0.9f, 2.0f, -2.0f)
                verticalLineToRelative(-4.0f)
                curveToRelative(0.0f, -1.1f, -0.9f, -2.0f, -2.0f, -2.0f)
                close()
                moveTo(8.0f, 18.0f)
                lineTo(6.0f, 18.0f)
                verticalLineToRelative(-2.0f)
                horizontalLineToRelative(2.0f)
                verticalLineToRelative(2.0f)
                close()
                moveTo(11.5f, 18.0f)
                horizontalLineToRelative(-2.0f)
                verticalLineToRelative(-2.0f)
                horizontalLineToRelative(2.0f)
                verticalLineToRelative(2.0f)
                close()
                moveTo(15.0f, 18.0f)
                horizontalLineToRelative(-2.0f)
                verticalLineToRelative(-2.0f)
                horizontalLineToRelative(2.0f)
                verticalLineToRelative(2.0f)
                close()
            }
        }
    }

    object Outlined {
        val AccountTree: ImageVector by lazy {
            aragentIcon("Outlined.AccountTree") {
                moveTo(22.0f, 11.0f)
                verticalLineTo(3.0f)
                horizontalLineToRelative(-7.0f)
                verticalLineToRelative(3.0f)
                horizontalLineTo(9.0f)
                verticalLineTo(3.0f)
                horizontalLineTo(2.0f)
                verticalLineToRelative(8.0f)
                horizontalLineToRelative(7.0f)
                verticalLineTo(8.0f)
                horizontalLineToRelative(2.0f)
                verticalLineToRelative(10.0f)
                horizontalLineToRelative(4.0f)
                verticalLineToRelative(3.0f)
                horizontalLineToRelative(7.0f)
                verticalLineToRelative(-8.0f)
                horizontalLineToRelative(-7.0f)
                verticalLineToRelative(3.0f)
                horizontalLineToRelative(-2.0f)
                verticalLineTo(8.0f)
                horizontalLineToRelative(2.0f)
                verticalLineToRelative(3.0f)
                horizontalLineTo(22.0f)
                close()
                moveTo(7.0f, 9.0f)
                horizontalLineTo(4.0f)
                verticalLineTo(5.0f)
                horizontalLineToRelative(3.0f)
                verticalLineTo(9.0f)
                close()
                moveTo(17.0f, 15.0f)
                horizontalLineToRelative(3.0f)
                verticalLineToRelative(4.0f)
                horizontalLineToRelative(-3.0f)
                verticalLineTo(15.0f)
                close()
                moveTo(17.0f, 5.0f)
                horizontalLineToRelative(3.0f)
                verticalLineToRelative(4.0f)
                horizontalLineToRelative(-3.0f)
                verticalLineTo(5.0f)
                close()
            }
        }

        val AddPhotoAlternate: ImageVector by lazy {
            aragentIcon("Outlined.AddPhotoAlternate") {
                moveTo(18.0f, 20.0f)
                lineTo(4.0f, 20.0f)
                lineTo(4.0f, 6.0f)
                horizontalLineToRelative(9.0f)
                lineTo(13.0f, 4.0f)
                lineTo(4.0f, 4.0f)
                curveToRelative(-1.1f, 0.0f, -2.0f, 0.9f, -2.0f, 2.0f)
                verticalLineToRelative(14.0f)
                curveToRelative(0.0f, 1.1f, 0.9f, 2.0f, 2.0f, 2.0f)
                horizontalLineToRelative(14.0f)
                curveToRelative(1.1f, 0.0f, 2.0f, -0.9f, 2.0f, -2.0f)
                verticalLineToRelative(-9.0f)
                horizontalLineToRelative(-2.0f)
                verticalLineToRelative(9.0f)
                close()
                moveTo(10.21f, 16.83f)
                lineToRelative(-1.96f, -2.36f)
                lineTo(5.5f, 18.0f)
                horizontalLineToRelative(11.0f)
                lineToRelative(-3.54f, -4.71f)
                close()
                moveTo(20.0f, 4.0f)
                lineTo(20.0f, 1.0f)
                horizontalLineToRelative(-2.0f)
                verticalLineToRelative(3.0f)
                horizontalLineToRelative(-3.0f)
                curveToRelative(0.01f, 0.01f, 0.0f, 2.0f, 0.0f, 2.0f)
                horizontalLineToRelative(3.0f)
                verticalLineToRelative(2.99f)
                curveToRelative(0.01f, 0.01f, 2.0f, 0.0f, 2.0f, 0.0f)
                lineTo(20.0f, 6.0f)
                horizontalLineToRelative(3.0f)
                lineTo(23.0f, 4.0f)
                horizontalLineToRelative(-3.0f)
                close()
            }
        }

        val ArrowDownCurvedRight: ImageVector by lazy {
            aragentStrokeIcon("Outlined.ArrowDownCurvedRight") {
                moveTo(6.5f, 4.0f)
                lineTo(6.5f, 12.0f)
                curveTo(6.5f, 16.2f, 9.7f, 18.5f, 13.8f, 18.5f)
                lineTo(18.8f, 18.5f)
                moveTo(14.5f, 14.5f)
                lineTo(18.8f, 18.5f)
                lineTo(14.5f, 22.5f)
            }
        }

        val ArrowDownRight: ImageVector by lazy {
            aragentStrokeIcon("Outlined.ArrowDownRight") {
                moveTo(5.0f, 5.0f)
                lineTo(19.0f, 19.0f)
                moveTo(19.0f, 11.0f)
                lineTo(19.0f, 19.0f)
                lineTo(11.0f, 19.0f)
            }
        }

        val ArrowDownToLine: ImageVector by lazy {
            aragentStrokeIcon("Outlined.ArrowDownToLine") {
                moveTo(12.0f, 3.0f)
                lineTo(12.0f, 15.0f)
                moveTo(6.0f, 10.0f)
                lineTo(12.0f, 16.0f)
                lineTo(18.0f, 10.0f)
                moveTo(4.0f, 21.0f)
                lineTo(20.0f, 21.0f)
            }
        }

        val AutoAwesome: ImageVector by lazy {
            aragentIcon("Outlined.AutoAwesome") {
                moveTo(19.0f, 9.0f)
                lineToRelative(1.25f, -2.75f)
                lineToRelative(2.75f, -1.25f)
                lineToRelative(-2.75f, -1.25f)
                lineToRelative(-1.25f, -2.75f)
                lineToRelative(-1.25f, 2.75f)
                lineToRelative(-2.75f, 1.25f)
                lineToRelative(2.75f, 1.25f)
                close()
                moveTo(19.0f, 15.0f)
                lineToRelative(-1.25f, 2.75f)
                lineToRelative(-2.75f, 1.25f)
                lineToRelative(2.75f, 1.25f)
                lineToRelative(1.25f, 2.75f)
                lineToRelative(1.25f, -2.75f)
                lineToRelative(2.75f, -1.25f)
                lineToRelative(-2.75f, -1.25f)
                close()
                moveTo(11.5f, 9.5f)
                lineTo(9.0f, 4.0f)
                lineTo(6.5f, 9.5f)
                lineTo(1.0f, 12.0f)
                lineToRelative(5.5f, 2.5f)
                lineTo(9.0f, 20.0f)
                lineToRelative(2.5f, -5.5f)
                lineTo(17.0f, 12.0f)
                lineTo(11.5f, 9.5f)
                close()
                moveTo(9.99f, 12.99f)
                lineTo(9.0f, 15.17f)
                lineToRelative(-0.99f, -2.18f)
                lineTo(5.83f, 12.0f)
                lineToRelative(2.18f, -0.99f)
                lineTo(9.0f, 8.83f)
                lineToRelative(0.99f, 2.18f)
                lineTo(12.17f, 12.0f)
                lineTo(9.99f, 12.99f)
                close()
            }
        }

        val BarChart: ImageVector by lazy {
            aragentIcon("Outlined.BarChart") {
                moveTo(4.0f, 9.0f)
                horizontalLineToRelative(4.0f)
                verticalLineToRelative(11.0f)
                horizontalLineToRelative(-4.0f)
                close()
                moveTo(16.0f, 13.0f)
                horizontalLineToRelative(4.0f)
                verticalLineToRelative(7.0f)
                horizontalLineToRelative(-4.0f)
                close()
                moveTo(10.0f, 4.0f)
                horizontalLineToRelative(4.0f)
                verticalLineToRelative(16.0f)
                horizontalLineToRelative(-4.0f)
                close()
            }
        }

        /** Up token arrow for the turn footer (mockup SVG stat). */
        val ArrowUpward: ImageVector by lazy {
            aragentStrokeIcon("Outlined.ArrowUpward") {
                moveTo(CENTER, 19.0f)
                lineTo(CENTER, 5.0f)
                moveTo(9.0f, 10.0f)
                lineTo(CENTER, 5.0f)
                lineTo(15.0f, 10.0f)
            }
        }

        /** Down token arrow for the turn footer (mockup SVG stat). */
        val ArrowDownward: ImageVector by lazy {
            aragentStrokeIcon("Outlined.ArrowDownward") {
                moveTo(CENTER, 5.0f)
                lineTo(CENTER, 19.0f)
                moveTo(9.0f, 14.0f)
                lineTo(CENTER, 19.0f)
                lineTo(15.0f, 14.0f)
            }
        }

        val Bolt: ImageVector by lazy {
            aragentIcon("Outlined.Bolt") {
                moveTo(13.0f, 2.0f)
                lineTo(4.0f, 14.0f)
                horizontalLineToRelative(6.0f)
                lineToRelative(-1.0f, 8.0f)
                lineTo(20.0f, 10.0f)
                horizontalLineToRelative(-6.0f)
                lineToRelative(-1.0f, -8.0f)
                close()
            }
        }

        val CallSplit: ImageVector by lazy {
            aragentIcon("Outlined.CallSplit") {
                moveTo(14.0f, 4.0f)
                lineToRelative(2.29f, 2.29f)
                lineToRelative(-2.88f, 2.88f)
                lineToRelative(1.42f, 1.42f)
                lineToRelative(2.88f, -2.88f)
                lineTo(20.0f, 10.0f)
                lineTo(20.0f, 4.0f)
                horizontalLineToRelative(-6.0f)
                close()
                moveTo(10.0f, 4.0f)
                lineTo(4.0f, 4.0f)
                verticalLineToRelative(6.0f)
                lineToRelative(2.29f, -2.29f)
                lineToRelative(4.71f, 4.7f)
                lineTo(11.0f, 20.0f)
                horizontalLineToRelative(2.0f)
                verticalLineToRelative(-8.41f)
                lineToRelative(-5.29f, -5.3f)
                lineTo(10.0f, 4.0f)
                close()
            }
        }

        val Checklist: ImageVector by lazy {
            aragentIcon("Outlined.Checklist") {
                moveTo(22.0f, 7.0f)
                horizontalLineToRelative(-9.0f)
                verticalLineToRelative(2.0f)
                horizontalLineToRelative(9.0f)
                verticalLineTo(7.0f)
                close()
                moveTo(22.0f, 15.0f)
                horizontalLineToRelative(-9.0f)
                verticalLineToRelative(2.0f)
                horizontalLineToRelative(9.0f)
                verticalLineTo(15.0f)
                close()
                moveTo(5.54f, 11.0f)
                lineTo(2.0f, 7.46f)
                lineToRelative(1.41f, -1.41f)
                lineToRelative(2.12f, 2.12f)
                lineToRelative(4.24f, -4.24f)
                lineToRelative(1.41f, 1.41f)
                lineTo(5.54f, 11.0f)
                close()
                moveTo(5.54f, 19.0f)
                lineTo(2.0f, 15.46f)
                lineToRelative(1.41f, -1.41f)
                lineToRelative(2.12f, 2.12f)
                lineToRelative(4.24f, -4.24f)
                lineToRelative(1.41f, 1.41f)
                lineTo(5.54f, 19.0f)
                close()
            }
        }

        val TodoChecklist: ImageVector by lazy {
            aragentStrokeIcon("Outlined.TodoChecklist") {
                moveTo(3.0f, 7.0f)
                lineTo(4.5f, 8.5f)
                lineTo(7.0f, 6.0f)
                moveTo(10.0f, 7.0f)
                lineTo(20.0f, 7.0f)
                moveTo(3.0f, 12.0f)
                lineTo(4.5f, 13.5f)
                lineTo(7.0f, 11.0f)
                moveTo(10.0f, 12.0f)
                lineTo(20.0f, 12.0f)
                moveTo(3.0f, 17.0f)
                lineTo(4.5f, 18.5f)
                lineTo(7.0f, 16.0f)
                moveTo(10.0f, 17.0f)
                lineTo(16.0f, 17.0f)
            }
        }

        /** Server stack: three rounded blocks with a status dot and
         *  drive slot each (top-bar compact action). Geometry in the
         *  24x24 viewport: blocks x=4..20, y bands 3.5..8 / 9.75..14.25 /
         *  16..20.5 (h=4.5, gap=1.75, margins 3.5 top and bottom),
         *  corner radius 1.5; dot center (7, band center) r=1.0. */
        val ServerStack: ImageVector by lazy {
            aragentStrokeIcon(
                "Outlined.ServerStack",
                strokeWidth = THIN_STROKE_WIDTH,
            ) {
                for (index in 0 until SERVER_BLOCKS) {
                    val top = SERVER_FIRST_TOP + index * SERVER_PITCH
                    roundRectPath(4.0f, top, 16.0f, 4.5f, 1.5f)
                    val centerY = top + 4.5f / 2
                    moveTo(6.0f, centerY)
                    arcTo(1.0f, 1.0f, 0.0f, false, true, 8.0f, centerY)
                    arcTo(1.0f, 1.0f, 0.0f, false, true, 6.0f, centerY)
                    close()
                    moveTo(10.0f, centerY)
                    lineTo(17.5f, centerY)
                }
            }
        }


        val Check: ImageVector by lazy {
            aragentIcon("Outlined.Check") {
                moveTo(9.0f, 16.17f)
                lineTo(4.83f, 12.0f)
                lineToRelative(-1.42f, 1.41f)
                lineTo(9.0f, 19.0f)
                lineTo(21.0f, 7.0f)
                lineToRelative(-1.41f, -1.41f)
                close()
            }
        }
        /** Empty todo square (pending): hollow square, stroke only. */
        val CheckBoxOutline: ImageVector by lazy {
            aragentStrokeIcon("Outlined.CheckBoxOutline") {
                moveTo(4.0f, 4.0f)
                lineTo(20.0f, 4.0f)
                lineTo(20.0f, 20.0f)
                lineTo(4.0f, 20.0f)
                close()
            }
        }
        /** Checked todo square: check glyph at todo-icon size, tint
         *  inherited (neutral for done-pending states; completed uses
         *  this with success tint for the green-check state). */
        val CheckBoxChecked: ImageVector by lazy {
            aragentStrokeIcon("Outlined.CheckBoxChecked") {
                moveTo(4.0f, 4.0f)
                lineTo(20.0f, 4.0f)
                lineTo(20.0f, 20.0f)
                lineTo(4.0f, 20.0f)
                close()
                moveTo(8.0f, 12.5f)
                lineTo(11.0f, 15.5f)
                lineTo(16.5f, 8.5f)
            }
        }
        val ChevronRight: ImageVector by lazy {
            aragentIcon("Outlined.ChevronRight") {
                moveTo(10.0f, 6.0f)
                lineTo(8.59f, 7.41f)
                lineTo(13.17f, 12.0f)
                lineToRelative(-4.58f, 4.59f)
                lineTo(10.0f, 18.0f)
                lineToRelative(6.0f, -6.0f)
                lineToRelative(-6.0f, -6.0f)
                close()
            }
        }

        val Clock: ImageVector by lazy {
            aragentStrokeIcon("Outlined.Clock") {
                moveTo(12.0f, 3.0f)
                curveTo(16.97f, 3.0f, 21.0f, 7.03f, 21.0f, 12.0f)
                curveTo(21.0f, 16.97f, 16.97f, 21.0f, 12.0f, 21.0f)
                curveTo(7.03f, 21.0f, 3.0f, 16.97f, 3.0f, 12.0f)
                curveTo(3.0f, 7.03f, 7.03f, 3.0f, 12.0f, 3.0f)
                close()
                moveTo(12.0f, 12.0f)
                lineTo(12.0f, 7.2f)
                moveTo(12.0f, 12.0f)
                lineTo(15.2f, 13.8f)
            }
        }

        /** Sun glyph for the light theme mode (same stroke family as
         *  [Clock]): disc of radius 4 plus eight compass rays. */
        val LightMode: ImageVector by lazy {
            aragentStrokeIcon("Outlined.LightMode") {
                moveTo(16.0f, 12.0f)
                curveTo(16.0f, 14.21f, 14.21f, 16.0f, 12.0f, 16.0f)
                curveTo(9.79f, 16.0f, 8.0f, 14.21f, 8.0f, 12.0f)
                curveTo(8.0f, 9.79f, 9.79f, 8.0f, 12.0f, 8.0f)
                curveTo(14.21f, 8.0f, 16.0f, 9.79f, 16.0f, 12.0f)
                close()
                moveTo(12.0f, 3.4f)
                lineTo(12.0f, 5.8f)
                moveTo(18.08f, 5.92f)
                lineTo(16.38f, 7.62f)
                moveTo(20.6f, 12.0f)
                lineTo(18.2f, 12.0f)
                moveTo(18.08f, 18.08f)
                lineTo(16.38f, 16.38f)
                moveTo(12.0f, 20.6f)
                lineTo(12.0f, 18.2f)
                moveTo(5.92f, 18.08f)
                lineTo(7.62f, 16.38f)
                moveTo(3.4f, 12.0f)
                lineTo(5.8f, 12.0f)
                moveTo(5.92f, 5.92f)
                lineTo(7.62f, 7.62f)
            }
        }

        /** Crescent glyph for the dark (AMOLED) theme mode: outer edge
         *  is the r=9 circle around (12,12) from the top tip (17.2,4.6)
         *  the long way round to the bottom tip (17.2,19.4); the inner
         *  edge is one cubic back up through (12.9,12). */
        val DarkMode: ImageVector by lazy {
            aragentStrokeIcon("Outlined.DarkMode") {
                moveTo(17.2f, 4.6f)
                curveTo(14.48f, 2.69f, 10.86f, 2.49f, 7.9f, 4.0f)
                curveTo(4.9f, 5.53f, 3.0f, 8.63f, 3.0f, 12.0f)
                curveTo(3.0f, 15.37f, 4.9f, 18.47f, 7.9f, 20.0f)
                curveTo(10.86f, 21.51f, 14.48f, 21.31f, 17.2f, 19.4f)
                curveTo(11.5f, 15.0f, 11.5f, 9.0f, 17.2f, 4.6f)
                close()
            }
        }

        /** Git branch glyph for git tool headers (mockup): fork with
         *  two nodes on the left spine and one on the right. */
        val GitBranch: ImageVector by lazy {
            aragentStrokeIcon("Outlined.GitBranch") {
                moveTo(BRANCH_LEFT_X, EDGE)
                verticalLineToRelative(BRANCH_SPINE_LEN)
                moveTo(BRANCH_RIGHT_X, BRANCH_RIGHT_TOP)
                verticalLineToRelative(EDGE)
                curveToRelative(
                    0.0f,
                    BRANCH_CURVE_DY,
                    BRANCH_CURVE_DX_NEG,
                    BRANCH_CURVE_DY,
                    BRANCH_CURVE_DX_NEG,
                    BRANCH_CURVE_DY,
                )
                horizontalLineToRelative(BRANCH_ARM_LEN_NEG)
                moveTo(BRANCH_LEFT_X, EDGE)
                curveToRelative(
                    0.0f,
                    BRANCH_NODE_DY_NEG,
                    BRANCH_NODE_DX,
                    BRANCH_NODE_DY_NEG,
                    BRANCH_NODE_DX,
                    0.0f,
                )
                curveToRelative(
                    BRANCH_NODE_DX,
                    0.0f,
                    BRANCH_NODE_DX2,
                    BRANCH_NODE_DY,
                    BRANCH_NODE_DX,
                    BRANCH_NODE_DY2,
                )
                curveToRelative(
                    0.0f,
                    BRANCH_NODE_DY,
                    BRANCH_NODE_DX,
                    BRANCH_NODE_DY2,
                    BRANCH_NODE_DX,
                    BRANCH_NODE_DY2,
                )
                curveTo(
                    BRANCH_LEFT_X,
                    BRANCH_NODE_Y,
                    BRANCH_NODE_X,
                    BRANCH_NODE_Y2,
                    BRANCH_NODE_X,
                    BRANCH_NODE_Y2,
                )
                moveTo(BRANCH_RIGHT_X, BRANCH_RIGHT_TOP)
                curveToRelative(
                    0.0f,
                    BRANCH_NODE_DY_NEG,
                    BRANCH_NODE_DX,
                    BRANCH_NODE_DY_NEG,
                    BRANCH_NODE_DX,
                    0.0f,
                )
                curveToRelative(
                    BRANCH_NODE_DX,
                    0.0f,
                    BRANCH_NODE_DX2,
                    BRANCH_NODE_DY,
                    BRANCH_NODE_DX,
                    BRANCH_NODE_DY2,
                )
                curveTo(
                    BRANCH_RIGHT_X,
                    BRANCH_NODE_Y,
                    BRANCH_NODE_X_R,
                    BRANCH_NODE_Y2,
                    BRANCH_NODE_X_R,
                    BRANCH_NODE_Y2,
                )
                close()
            }
        }

        /** Grep match counter glyph (mockup/rules): ring with a filled
         *  center dot, before the match count in the facts slot. */
        val MatchRing: ImageVector by lazy {
            aragentStrokeIcon("Outlined.MatchRing") {
                // Outer ring (same path as Clock) + inner dot circle of
                // radius MATCH_RING_DOT_RADIUS around the center (12, 12);
                // the kappa offset keeps the dot round: c = r * 0.5523.
                moveTo(12.0f, 3.0f)
                curveTo(16.97f, 3.0f, 21.0f, 7.03f, 21.0f, 12.0f)
                curveTo(21.0f, 16.97f, 16.97f, 21.0f, 12.0f, 21.0f)
                curveTo(7.03f, 21.0f, 3.0f, 16.97f, 3.0f, 12.0f)
                curveTo(3.0f, 7.03f, 7.03f, 3.0f, 12.0f, 3.0f)
                close()
                val dotEdge = CENTER + DOT_RADIUS
                val dotKappa = CENTER + DOT_RADIUS * KAPPA
                val dotFarKappa = CENTER - DOT_RADIUS * KAPPA
                moveTo(dotEdge, CENTER)
                curveTo(dotEdge, dotKappa, dotKappa, dotEdge, CENTER, dotEdge)
                curveTo(dotFarKappa, dotEdge, CENTER - DOT_RADIUS, dotKappa, CENTER - DOT_RADIUS, CENTER)
                curveTo(CENTER - DOT_RADIUS, dotFarKappa, dotFarKappa, CENTER - DOT_RADIUS, CENTER, CENTER - DOT_RADIUS)
                curveTo(dotKappa, CENTER - DOT_RADIUS, dotEdge, dotFarKappa, dotEdge, CENTER)
                close()
            }
        }

        /** Globe outline for web-search headers (mockup): outer ring,
         *  equator, and the meridian bulging [GLOBE_MERIDIAN_OFFSET]
         *  sideways from the center line. */
        val Language: ImageVector by lazy {
            aragentStrokeIcon("Outlined.Language") {
                moveTo(CENTER, EDGE)
                curveTo(RING_KAPPA_EDGE, EDGE, RING_EDGE, RING_KAPPA_CENTER, RING_EDGE, CENTER)
                curveTo(RING_EDGE, RING_KAPPA_EDGE_FAR, RING_KAPPA_EDGE, RING_EDGE, CENTER, RING_EDGE)
                curveTo(RING_KAPPA_EDGE_FAR, RING_EDGE, EDGE, RING_KAPPA_EDGE, EDGE, CENTER)
                curveTo(EDGE, RING_KAPPA_CENTER, RING_KAPPA_EDGE, EDGE, CENTER, EDGE)
                close()
                moveTo(EDGE, CENTER)
                horizontalLineToRelative(VIEWPORT_SPAN)
                moveTo(CENTER, EDGE)
                curveToRelative(
                    GLOBE_MERIDIAN_OFFSET,
                    GLOBE_MERIDIAN_STEP,
                    GLOBE_MERIDIAN_OFFSET,
                    GLOBE_MERIDIAN_TOP,
                    GLOBE_MERIDIAN_OFFSET,
                    GLOBE_MERIDIAN_STEP,
                )
                curveToRelative(
                    GLOBE_MERIDIAN_STEP_NEG,
                    GLOBE_MERIDIAN_TOP,
                    GLOBE_MERIDIAN_OFFSET_NEG,
                    GLOBE_MERIDIAN_STEP_NEG,
                    GLOBE_MERIDIAN_OFFSET_NEG,
                    GLOBE_MERIDIAN_STEP_NEG,
                )
                curveToRelative(
                    GLOBE_MERIDIAN_OFFSET_NEG,
                    GLOBE_MERIDIAN_STEP,
                    GLOBE_MERIDIAN_OFFSET_NEG,
                    GLOBE_MERIDIAN_TOP,
                    GLOBE_MERIDIAN_OFFSET_NEG,
                    GLOBE_MERIDIAN_STEP_NEG,
                )
                close()
            }
        }

        /** Help-circle outline for ask headers (mockup): ring plus the
         *  question hook and dot below the center. */
        val HelpOutline: ImageVector by lazy {
            aragentStrokeIcon("Outlined.HelpOutline") {
                moveTo(CENTER, EDGE)
                curveTo(RING_KAPPA_EDGE, EDGE, RING_EDGE, RING_KAPPA_CENTER, RING_EDGE, CENTER)
                curveTo(RING_EDGE, RING_KAPPA_EDGE_FAR, RING_KAPPA_EDGE, RING_EDGE, CENTER, RING_EDGE)
                curveTo(RING_KAPPA_EDGE_FAR, RING_EDGE, EDGE, RING_KAPPA_EDGE, EDGE, CENTER)
                curveTo(EDGE, RING_KAPPA_CENTER, RING_KAPPA_EDGE, EDGE, CENTER, EDGE)
                close()
                moveTo(HELP_HOOK_START_X, HELP_HOOK_START_Y)
                curveToRelative(0.0f, HELP_HOOK_DY1, HELP_HOOK_DX1, HELP_HOOK_DY2, HELP_HOOK_DX3, HELP_HOOK_DY3)
                curveToRelative(HELP_HOOK_DX2, 0.0f, HELP_HOOK_DY3, HELP_HOOK_DX3, HELP_HOOK_DY4, HELP_HOOK_DY5)
                moveTo(CENTER, HELP_DOT_Y)
                lineTo(CENTER, HELP_DOT_Y_EPS)
            }
        }

        val Code: ImageVector by lazy {
            aragentIcon("Outlined.Code") {
                moveTo(9.4f, 16.6f)
                lineTo(4.8f, 12.0f)
                lineToRelative(4.6f, -4.6f)
                lineTo(8.0f, 6.0f)
                lineToRelative(-6.0f, 6.0f)
                lineToRelative(6.0f, 6.0f)
                lineToRelative(1.4f, -1.4f)
                close()
                moveTo(14.6f, 16.6f)
                lineToRelative(4.6f, -4.6f)
                lineToRelative(-4.6f, -4.6f)
                lineTo(16.0f, 6.0f)
                lineToRelative(6.0f, 6.0f)
                lineToRelative(-6.0f, 6.0f)
                lineToRelative(-1.4f, -1.4f)
                close()
            }
        }

        val ContentCopy: ImageVector by lazy {
            aragentIcon("Outlined.ContentCopy") {
                moveTo(16.0f, 1.0f)
                lineTo(4.0f, 1.0f)
                curveToRelative(-1.1f, 0.0f, -2.0f, 0.9f, -2.0f, 2.0f)
                verticalLineToRelative(14.0f)
                horizontalLineToRelative(2.0f)
                lineTo(4.0f, 3.0f)
                horizontalLineToRelative(12.0f)
                lineTo(16.0f, 1.0f)
                close()
                moveTo(19.0f, 5.0f)
                lineTo(8.0f, 5.0f)
                curveToRelative(-1.1f, 0.0f, -2.0f, 0.9f, -2.0f, 2.0f)
                verticalLineToRelative(14.0f)
                curveToRelative(0.0f, 1.1f, 0.9f, 2.0f, 2.0f, 2.0f)
                horizontalLineToRelative(11.0f)
                curveToRelative(1.1f, 0.0f, 2.0f, -0.9f, 2.0f, -2.0f)
                lineTo(21.0f, 7.0f)
                curveToRelative(0.0f, -1.1f, -0.9f, -2.0f, -2.0f, -2.0f)
                close()
                moveTo(19.0f, 21.0f)
                lineTo(8.0f, 21.0f)
                lineTo(8.0f, 7.0f)
                horizontalLineToRelative(11.0f)
                verticalLineToRelative(14.0f)
                close()
            }
        }

        val CreateNewFolder: ImageVector by lazy {
            aragentIcon("Outlined.CreateNewFolder") {
                moveTo(20.0f, 6.0f)
                horizontalLineToRelative(-8.0f)
                lineToRelative(-2.0f, -2.0f)
                lineTo(4.0f, 4.0f)
                curveToRelative(-1.11f, 0.0f, -1.99f, 0.89f, -1.99f, 2.0f)
                lineTo(2.0f, 18.0f)
                curveToRelative(0.0f, 1.11f, 0.89f, 2.0f, 2.0f, 2.0f)
                horizontalLineToRelative(16.0f)
                curveToRelative(1.11f, 0.0f, 2.0f, -0.89f, 2.0f, -2.0f)
                lineTo(22.0f, 8.0f)
                curveToRelative(0.0f, -1.11f, -0.89f, -2.0f, -2.0f, -2.0f)
                close()
                moveTo(20.0f, 18.0f)
                lineTo(4.0f, 18.0f)
                lineTo(4.0f, 6.0f)
                horizontalLineToRelative(5.17f)
                lineToRelative(2.0f, 2.0f)
                lineTo(20.0f, 8.0f)
                verticalLineToRelative(10.0f)
                close()
                moveTo(12.0f, 14.0f)
                horizontalLineToRelative(2.0f)
                verticalLineToRelative(2.0f)
                horizontalLineToRelative(2.0f)
                verticalLineToRelative(-2.0f)
                horizontalLineToRelative(2.0f)
                verticalLineToRelative(-2.0f)
                horizontalLineToRelative(-2.0f)
                verticalLineToRelative(-2.0f)
                horizontalLineToRelative(-2.0f)
                verticalLineToRelative(2.0f)
                horizontalLineToRelative(-2.0f)
                close()
            }
        }

        val Description: ImageVector by lazy {
            aragentIcon("Outlined.Description") {
                moveTo(8.0f, 16.0f)
                horizontalLineToRelative(8.0f)
                verticalLineToRelative(2.0f)
                lineTo(8.0f, 18.0f)
                close()
                moveTo(8.0f, 12.0f)
                horizontalLineToRelative(8.0f)
                verticalLineToRelative(2.0f)
                lineTo(8.0f, 14.0f)
                close()
                moveTo(14.0f, 2.0f)
                lineTo(6.0f, 2.0f)
                curveToRelative(-1.1f, 0.0f, -2.0f, 0.9f, -2.0f, 2.0f)
                verticalLineToRelative(16.0f)
                curveToRelative(0.0f, 1.1f, 0.89f, 2.0f, 1.99f, 2.0f)
                lineTo(18.0f, 22.0f)
                curveToRelative(1.1f, 0.0f, 2.0f, -0.9f, 2.0f, -2.0f)
                lineTo(20.0f, 8.0f)
                lineToRelative(-6.0f, -6.0f)
                close()
                moveTo(18.0f, 20.0f)
                lineTo(6.0f, 20.0f)
                lineTo(6.0f, 4.0f)
                horizontalLineToRelative(7.0f)
                verticalLineToRelative(5.0f)
                horizontalLineToRelative(5.0f)
                verticalLineToRelative(11.0f)
                close()
            }
        }

        val EditNote: ImageVector by lazy {
            aragentIcon("Outlined.EditNote") {
                moveTo(3.0f, 10.0f)
                horizontalLineToRelative(11.0f)
                verticalLineToRelative(2.0f)
                horizontalLineTo(3.0f)
                verticalLineTo(10.0f)
                close()
                moveTo(3.0f, 8.0f)
                horizontalLineToRelative(11.0f)
                verticalLineTo(6.0f)
                horizontalLineTo(3.0f)
                verticalLineTo(8.0f)
                close()
                moveTo(3.0f, 16.0f)
                horizontalLineToRelative(7.0f)
                verticalLineToRelative(-2.0f)
                horizontalLineTo(3.0f)
                verticalLineTo(16.0f)
                close()
                moveTo(18.01f, 12.87f)
                lineToRelative(0.71f, -0.71f)
                curveToRelative(0.39f, -0.39f, 1.02f, -0.39f, 1.41f, 0.0f)
                lineToRelative(0.71f, 0.71f)
                curveToRelative(0.39f, 0.39f, 0.39f, 1.02f, 0.0f, 1.41f)
                lineToRelative(-0.71f, 0.71f)
                lineTo(18.01f, 12.87f)
                close()
                moveTo(17.3f, 13.58f)
                lineToRelative(-5.3f, 5.3f)
                verticalLineTo(21.0f)
                horizontalLineToRelative(2.12f)
                lineToRelative(5.3f, -5.3f)
                lineTo(17.3f, 13.58f)
                close()
            }
        }

        val ErrorOutline: ImageVector by lazy {
            aragentIcon("Outlined.ErrorOutline") {
                moveTo(11.0f, 15.0f)
                horizontalLineToRelative(2.0f)
                verticalLineToRelative(2.0f)
                horizontalLineToRelative(-2.0f)
                verticalLineToRelative(-2.0f)
                close()
                moveTo(11.0f, 7.0f)
                horizontalLineToRelative(2.0f)
                verticalLineToRelative(6.0f)
                horizontalLineToRelative(-2.0f)
                lineTo(11.0f, 7.0f)
                close()
                moveTo(11.99f, 2.0f)
                curveTo(6.47f, 2.0f, 2.0f, 6.48f, 2.0f, 12.0f)
                reflectiveCurveToRelative(4.47f, 10.0f, 9.99f, 10.0f)
                curveTo(17.52f, 22.0f, 22.0f, 17.52f, 22.0f, 12.0f)
                reflectiveCurveTo(17.52f, 2.0f, 11.99f, 2.0f)
                close()
                moveTo(12.0f, 20.0f)
                curveToRelative(-4.42f, 0.0f, -8.0f, -3.58f, -8.0f, -8.0f)
                reflectiveCurveToRelative(3.58f, -8.0f, 8.0f, -8.0f)
                reflectiveCurveToRelative(8.0f, 3.58f, 8.0f, 8.0f)
                reflectiveCurveToRelative(-3.58f, 8.0f, -8.0f, 8.0f)
                close()
            }
        }

        val ExpandLess: ImageVector by lazy {
            aragentIcon("Outlined.ExpandLess") {
                moveTo(12.0f, 8.0f)
                lineToRelative(-6.0f, 6.0f)
                lineToRelative(1.41f, 1.41f)
                lineTo(12.0f, 10.83f)
                lineToRelative(4.59f, 4.58f)
                lineTo(18.0f, 14.0f)
                lineToRelative(-6.0f, -6.0f)
                close()
            }
        }

        val ExpandMore: ImageVector by lazy {
            aragentIcon("Outlined.ExpandMore") {
                moveTo(16.59f, 8.59f)
                lineTo(12.0f, 13.17f)
                lineTo(7.41f, 8.59f)
                lineTo(6.0f, 10.0f)
                lineToRelative(6.0f, 6.0f)
                lineToRelative(6.0f, -6.0f)
                lineToRelative(-1.41f, -1.41f)
                close()
            }
        }

        val FileUpload: ImageVector by lazy {
            aragentIcon("Outlined.FileUpload") {
                moveTo(18.0f, 15.0f)
                verticalLineToRelative(3.0f)
                horizontalLineTo(6.0f)
                verticalLineToRelative(-3.0f)
                horizontalLineTo(4.0f)
                verticalLineToRelative(3.0f)
                curveToRelative(0.0f, 1.1f, 0.9f, 2.0f, 2.0f, 2.0f)
                horizontalLineToRelative(12.0f)
                curveToRelative(1.1f, 0.0f, 2.0f, -0.9f, 2.0f, -2.0f)
                verticalLineToRelative(-3.0f)
                horizontalLineTo(18.0f)
                close()
                moveTo(7.0f, 9.0f)
                lineToRelative(1.41f, 1.41f)
                lineTo(11.0f, 7.83f)
                verticalLineTo(16.0f)
                horizontalLineToRelative(2.0f)
                verticalLineTo(7.83f)
                lineToRelative(2.59f, 2.58f)
                lineTo(17.0f, 9.0f)
                lineToRelative(-5.0f, -5.0f)
                lineTo(7.0f, 9.0f)
                close()
            }
        }

        val FloppyDisk: ImageVector by lazy {
            aragentStrokeIcon("Outlined.FloppyDisk") {
                moveTo(5.0f, 3.0f)
                lineTo(15.0f, 3.0f)
                lineTo(21.0f, 9.0f)
                lineTo(21.0f, 21.0f)
                lineTo(5.0f, 21.0f)
                close()
                moveTo(8.0f, 3.0f)
                lineTo(8.0f, 9.5f)
                lineTo(16.0f, 9.5f)
                lineTo(16.0f, 3.0f)
            }
        }

        val Folder: ImageVector by lazy {
            aragentIcon("Outlined.Folder") {
                moveTo(9.17f, 6.0f)
                lineToRelative(2.0f, 2.0f)
                horizontalLineTo(20.0f)
                verticalLineToRelative(10.0f)
                horizontalLineTo(4.0f)
                verticalLineTo(6.0f)
                horizontalLineToRelative(5.17f)
                moveTo(10.0f, 4.0f)
                horizontalLineTo(4.0f)
                curveToRelative(-1.1f, 0.0f, -1.99f, 0.9f, -1.99f, 2.0f)
                lineTo(2.0f, 18.0f)
                curveToRelative(0.0f, 1.1f, 0.9f, 2.0f, 2.0f, 2.0f)
                horizontalLineToRelative(16.0f)
                curveToRelative(1.1f, 0.0f, 2.0f, -0.9f, 2.0f, -2.0f)
                verticalLineTo(8.0f)
                curveToRelative(0.0f, -1.1f, -0.9f, -2.0f, -2.0f, -2.0f)
                horizontalLineToRelative(-8.0f)
                lineToRelative(-2.0f, -2.0f)
                close()
            }
        }

        val FolderOpen: ImageVector by lazy {
            aragentIcon("Outlined.FolderOpen") {
                moveTo(20.0f, 6.0f)
                horizontalLineToRelative(-8.0f)
                lineToRelative(-2.0f, -2.0f)
                lineTo(4.0f, 4.0f)
                curveToRelative(-1.1f, 0.0f, -1.99f, 0.9f, -1.99f, 2.0f)
                lineTo(2.0f, 18.0f)
                curveToRelative(0.0f, 1.1f, 0.9f, 2.0f, 2.0f, 2.0f)
                horizontalLineToRelative(16.0f)
                curveToRelative(1.1f, 0.0f, 2.0f, -0.9f, 2.0f, -2.0f)
                lineTo(22.0f, 8.0f)
                curveToRelative(0.0f, -1.1f, -0.9f, -2.0f, -2.0f, -2.0f)
                close()
                moveTo(20.0f, 18.0f)
                lineTo(4.0f, 18.0f)
                lineTo(4.0f, 8.0f)
                horizontalLineToRelative(16.0f)
                verticalLineToRelative(10.0f)
                close()
            }
        }

        val Groups: ImageVector by lazy {
            aragentIcon("Outlined.Groups") {
                moveTo(4.0f, 13.0f)
                curveToRelative(1.1f, 0.0f, 2.0f, -0.9f, 2.0f, -2.0f)
                curveToRelative(0.0f, -1.1f, -0.9f, -2.0f, -2.0f, -2.0f)
                reflectiveCurveToRelative(-2.0f, 0.9f, -2.0f, 2.0f)
                curveTo(2.0f, 12.1f, 2.9f, 13.0f, 4.0f, 13.0f)
                close()
                moveTo(5.13f, 14.1f)
                curveTo(4.76f, 14.04f, 4.39f, 14.0f, 4.0f, 14.0f)
                curveToRelative(-0.99f, 0.0f, -1.93f, 0.21f, -2.78f, 0.58f)
                curveTo(0.48f, 14.9f, 0.0f, 15.62f, 0.0f, 16.43f)
                verticalLineTo(18.0f)
                lineToRelative(4.5f, 0.0f)
                verticalLineToRelative(-1.61f)
                curveTo(4.5f, 15.56f, 4.73f, 14.78f, 5.13f, 14.1f)
                close()
                moveTo(20.0f, 13.0f)
                curveToRelative(1.1f, 0.0f, 2.0f, -0.9f, 2.0f, -2.0f)
                curveToRelative(0.0f, -1.1f, -0.9f, -2.0f, -2.0f, -2.0f)
                reflectiveCurveToRelative(-2.0f, 0.9f, -2.0f, 2.0f)
                curveTo(18.0f, 12.1f, 18.9f, 13.0f, 20.0f, 13.0f)
                close()
                moveTo(24.0f, 16.43f)
                curveToRelative(0.0f, -0.81f, -0.48f, -1.53f, -1.22f, -1.85f)
                curveTo(21.93f, 14.21f, 20.99f, 14.0f, 20.0f, 14.0f)
                curveToRelative(-0.39f, 0.0f, -0.76f, 0.04f, -1.13f, 0.1f)
                curveToRelative(0.4f, 0.68f, 0.63f, 1.46f, 0.63f, 2.29f)
                verticalLineTo(18.0f)
                lineToRelative(4.5f, 0.0f)
                verticalLineTo(16.43f)
                close()
                moveTo(16.24f, 13.65f)
                curveToRelative(-1.17f, -0.52f, -2.61f, -0.9f, -4.24f, -0.9f)
                curveToRelative(-1.63f, 0.0f, -3.07f, 0.39f, -4.24f, 0.9f)
                curveTo(6.68f, 14.13f, 6.0f, 15.21f, 6.0f, 16.39f)
                verticalLineTo(18.0f)
                horizontalLineToRelative(12.0f)
                verticalLineToRelative(-1.61f)
                curveTo(18.0f, 15.21f, 17.32f, 14.13f, 16.24f, 13.65f)
                close()
                moveTo(8.07f, 16.0f)
                curveToRelative(0.09f, -0.23f, 0.13f, -0.39f, 0.91f, -0.69f)
                curveToRelative(0.97f, -0.38f, 1.99f, -0.56f, 3.02f, -0.56f)
                reflectiveCurveToRelative(2.05f, 0.18f, 3.02f, 0.56f)
                curveToRelative(0.77f, 0.3f, 0.81f, 0.46f, 0.91f, 0.69f)
                horizontalLineTo(8.07f)
                close()
                moveTo(12.0f, 8.0f)
                curveToRelative(0.55f, 0.0f, 1.0f, 0.45f, 1.0f, 1.0f)
                reflectiveCurveToRelative(-0.45f, 1.0f, -1.0f, 1.0f)
                reflectiveCurveToRelative(-1.0f, -0.45f, -1.0f, -1.0f)
                reflectiveCurveTo(11.45f, 8.0f, 12.0f, 8.0f)
                moveTo(12.0f, 6.0f)
                curveToRelative(-1.66f, 0.0f, -3.0f, 1.34f, -3.0f, 3.0f)
                curveToRelative(0.0f, 1.66f, 1.34f, 3.0f, 3.0f, 3.0f)
                reflectiveCurveToRelative(3.0f, -1.34f, 3.0f, -3.0f)
                curveTo(15.0f, 7.34f, 13.66f, 6.0f, 12.0f, 6.0f)
                lineTo(12.0f, 6.0f)
                close()
            }
        }

        val History: ImageVector by lazy {
            aragentIcon("Outlined.History") {
                moveTo(13.0f, 3.0f)
                curveToRelative(-4.97f, 0.0f, -9.0f, 4.03f, -9.0f, 9.0f)
                lineTo(1.0f, 12.0f)
                lineToRelative(3.89f, 3.89f)
                lineToRelative(0.07f, 0.14f)
                lineTo(9.0f, 12.0f)
                lineTo(6.0f, 12.0f)
                curveToRelative(0.0f, -3.87f, 3.13f, -7.0f, 7.0f, -7.0f)
                reflectiveCurveToRelative(7.0f, 3.13f, 7.0f, 7.0f)
                reflectiveCurveToRelative(-3.13f, 7.0f, -7.0f, 7.0f)
                curveToRelative(-1.93f, 0.0f, -3.68f, -0.79f, -4.94f, -2.06f)
                lineToRelative(-1.42f, 1.42f)
                curveTo(8.27f, 19.99f, 10.51f, 21.0f, 13.0f, 21.0f)
                curveToRelative(4.97f, 0.0f, 9.0f, -4.03f, 9.0f, -9.0f)
                reflectiveCurveToRelative(-4.03f, -9.0f, -9.0f, -9.0f)
                close()
                moveTo(12.0f, 8.0f)
                verticalLineToRelative(5.0f)
                lineToRelative(4.25f, 2.52f)
                lineToRelative(0.77f, -1.28f)
                lineToRelative(-3.52f, -2.09f)
                lineTo(13.5f, 8.0f)
                close()
            }
        }

        /** Material Undo glyph: rewind action without the History icon. */
        @Suppress("MagicNumber")
        val Undo: ImageVector by lazy {
            aragentIcon("Outlined.Undo") {
                moveTo(12.5f, 8.0f)
                curveToRelative(-2.65f, 0.0f, -5.05f, 0.99f, -6.9f, 2.6f)
                lineTo(2.0f, 7.0f)
                verticalLineTo(16.0f)
                horizontalLineTo(11.0f)
                lineToRelative(-3.62f, -3.62f)
                curveToRelative(1.39f, -1.16f, 3.16f, -1.88f, 5.12f, -1.88f)
                curveToRelative(3.54f, 0.0f, 6.55f, 2.31f, 7.6f, 5.5f)
                lineToRelative(2.37f, -0.78f)
                curveTo(21.08f, 11.03f, 17.15f, 8.0f, 12.5f, 8.0f)
                close()
            }
        }

        /** Pulse glyph for the Diagnostics destination: 24x24 stroke
         *  family, clean 1.5dp hairline. */
        val Diagnostics: ImageVector by lazy {
            aragentStrokeIcon("Outlined.Diagnostics", strokeWidth = THIN_STROKE_WIDTH) {
                moveTo(3.0f, 12.0f)
                horizontalLineTo(7.0f)
                lineTo(10.0f, 4.0f)
                lineTo(14.0f, 20.0f)
                lineTo(17.0f, 12.0f)
                horizontalLineTo(21.0f)
            }
        }

        val Image: ImageVector by lazy {
            aragentIcon("Outlined.Image") {
                moveTo(19.0f, 5.0f)
                verticalLineToRelative(14.0f)
                lineTo(5.0f, 19.0f)
                lineTo(5.0f, 5.0f)
                horizontalLineToRelative(14.0f)
                moveToRelative(0.0f, -2.0f)
                lineTo(5.0f, 3.0f)
                curveToRelative(-1.1f, 0.0f, -2.0f, 0.9f, -2.0f, 2.0f)
                verticalLineToRelative(14.0f)
                curveToRelative(0.0f, 1.1f, 0.9f, 2.0f, 2.0f, 2.0f)
                horizontalLineToRelative(14.0f)
                curveToRelative(1.1f, 0.0f, 2.0f, -0.9f, 2.0f, -2.0f)
                lineTo(21.0f, 5.0f)
                curveToRelative(0.0f, -1.1f, -0.9f, -2.0f, -2.0f, -2.0f)
                close()
                moveTo(14.14f, 11.86f)
                lineToRelative(-3.0f, 3.87f)
                lineTo(9.0f, 13.14f)
                lineTo(6.0f, 17.0f)
                horizontalLineToRelative(12.0f)
                lineToRelative(-3.86f, -5.14f)
                close()
            }
        }


        val Info: ImageVector by lazy {
            aragentIcon("Outlined.Info") {
                moveTo(12.0f, 2.0f)
                curveToRelative(-5.52f, 0.0f, -10.0f, 4.48f, -10.0f, 10.0f)
                reflectiveCurveToRelative(4.48f, 10.0f, 10.0f, 10.0f)
                reflectiveCurveToRelative(10.0f, -4.48f, 10.0f, -10.0f)
                reflectiveCurveToRelative(-4.48f, -10.0f, -10.0f, -10.0f)
                close()
                moveTo(13.0f, 17.0f)
                horizontalLineToRelative(-2.0f)
                verticalLineToRelative(-6.0f)
                horizontalLineToRelative(2.0f)
                verticalLineToRelative(6.0f)
                close()
                moveTo(11.0f, 9.0f)
                horizontalLineToRelative(2.0f)
                verticalLineToRelative(-2.0f)
                horizontalLineToRelative(-2.0f)
                verticalLineToRelative(2.0f)
                close()
            }
        }
        val OpenInBrowser: ImageVector by lazy {
            aragentIcon("Outlined.OpenInBrowser") {
                moveTo(19.0f, 4.0f)
                lineTo(5.0f, 4.0f)
                curveToRelative(-1.11f, 0.0f, -2.0f, 0.9f, -2.0f, 2.0f)
                verticalLineToRelative(12.0f)
                curveToRelative(0.0f, 1.1f, 0.89f, 2.0f, 2.0f, 2.0f)
                horizontalLineToRelative(4.0f)
                verticalLineToRelative(-2.0f)
                lineTo(5.0f, 18.0f)
                lineTo(5.0f, 8.0f)
                horizontalLineToRelative(14.0f)
                verticalLineToRelative(10.0f)
                horizontalLineToRelative(-4.0f)
                verticalLineToRelative(2.0f)
                horizontalLineToRelative(4.0f)
                curveToRelative(1.1f, 0.0f, 2.0f, -0.9f, 2.0f, -2.0f)
                lineTo(21.0f, 6.0f)
                curveToRelative(0.0f, -1.1f, -0.89f, -2.0f, -2.0f, -2.0f)
                close()
                moveTo(12.0f, 10.0f)
                lineToRelative(-4.0f, 4.0f)
                horizontalLineToRelative(3.0f)
                verticalLineToRelative(6.0f)
                horizontalLineToRelative(2.0f)
                verticalLineToRelative(-6.0f)
                horizontalLineToRelative(3.0f)
                lineToRelative(-4.0f, -4.0f)
                close()
            }
        }

        val PlaylistAdd: ImageVector by lazy {
            aragentIcon("Outlined.PlaylistAdd") {
                moveTo(14.0f, 10.0f)
                horizontalLineTo(3.0f)
                verticalLineToRelative(2.0f)
                horizontalLineToRelative(11.0f)
                verticalLineTo(10.0f)
                close()
                moveTo(14.0f, 6.0f)
                horizontalLineTo(3.0f)
                verticalLineToRelative(2.0f)
                horizontalLineToRelative(11.0f)
                verticalLineTo(6.0f)
                close()
                moveTo(18.0f, 14.0f)
                verticalLineToRelative(-4.0f)
                horizontalLineToRelative(-2.0f)
                verticalLineToRelative(4.0f)
                horizontalLineToRelative(-4.0f)
                verticalLineToRelative(2.0f)
                horizontalLineToRelative(4.0f)
                verticalLineToRelative(4.0f)
                horizontalLineToRelative(2.0f)
                verticalLineToRelative(-4.0f)
                horizontalLineToRelative(4.0f)
                verticalLineToRelative(-2.0f)
                horizontalLineTo(18.0f)
                close()
                moveTo(3.0f, 16.0f)
                horizontalLineToRelative(7.0f)
                verticalLineToRelative(-2.0f)
                horizontalLineTo(3.0f)
                verticalLineTo(16.0f)
                close()
            }
        }

        val Psychology: ImageVector by lazy {
            aragentIcon("Outlined.Psychology") {
                moveTo(15.82f, 7.22f)
                lineToRelative(-1.0f, 0.4f)
                curveToRelative(-0.21f, -0.16f, -0.43f, -0.29f, -0.67f, -0.39f)
                lineTo(14.0f, 6.17f)
                curveTo(13.98f, 6.07f, 13.9f, 6.0f, 13.8f, 6.0f)
                horizontalLineToRelative(-1.6f)
                curveToRelative(-0.1f, 0.0f, -0.18f, 0.07f, -0.19f, 0.17f)
                lineToRelative(-0.15f, 1.06f)
                curveToRelative(-0.24f, 0.1f, -0.47f, 0.23f, -0.67f, 0.39f)
                lineToRelative(-1.0f, -0.4f)
                curveToRelative(-0.09f, -0.03f, -0.2f, 0.0f, -0.24f, 0.09f)
                lineToRelative(-0.8f, 1.38f)
                curveToRelative(-0.05f, 0.09f, -0.03f, 0.2f, 0.05f, 0.26f)
                lineToRelative(0.85f, 0.66f)
                curveTo(10.02f, 9.73f, 10.0f, 9.87f, 10.0f, 10.0f)
                curveToRelative(0.0f, 0.13f, 0.01f, 0.26f, 0.03f, 0.39f)
                lineToRelative(-0.84f, 0.66f)
                curveToRelative(-0.08f, 0.06f, -0.1f, 0.17f, -0.05f, 0.25f)
                lineToRelative(0.8f, 1.39f)
                curveToRelative(0.05f, 0.09f, 0.15f, 0.12f, 0.25f, 0.09f)
                lineToRelative(0.99f, -0.4f)
                curveToRelative(0.21f, 0.16f, 0.43f, 0.29f, 0.68f, 0.39f)
                lineTo(12.0f, 13.83f)
                curveToRelative(0.02f, 0.1f, 0.1f, 0.17f, 0.2f, 0.17f)
                horizontalLineToRelative(1.6f)
                curveToRelative(0.1f, 0.0f, 0.18f, -0.07f, 0.2f, -0.17f)
                lineToRelative(0.15f, -1.06f)
                curveToRelative(0.24f, -0.1f, 0.47f, -0.23f, 0.67f, -0.39f)
                lineToRelative(0.99f, 0.4f)
                curveToRelative(0.09f, 0.04f, 0.2f, 0.0f, 0.24f, -0.09f)
                lineToRelative(0.8f, -1.39f)
                curveToRelative(0.05f, -0.09f, 0.03f, -0.19f, -0.05f, -0.25f)
                lineToRelative(-0.83f, -0.66f)
                curveTo(15.99f, 10.26f, 16.0f, 10.13f, 16.0f, 10.0f)
                curveToRelative(0.0f, -0.14f, -0.01f, -0.27f, -0.03f, -0.39f)
                lineToRelative(0.85f, -0.66f)
                curveToRelative(0.08f, -0.06f, 0.1f, -0.17f, 0.05f, -0.26f)
                lineToRelative(-0.8f, -1.38f)
                curveTo(16.02f, 7.22f, 15.91f, 7.19f, 15.82f, 7.22f)
                close()
                moveTo(13.0f, 11.43f)
                curveToRelative(-0.79f, 0.0f, -1.43f, -0.64f, -1.43f, -1.43f)
                reflectiveCurveTo(12.21f, 8.57f, 13.0f, 8.57f)
                reflectiveCurveToRelative(1.43f, 0.64f, 1.43f, 1.43f)
                reflectiveCurveTo(13.79f, 11.43f, 13.0f, 11.43f)
                close()
                moveTo(19.94f, 9.06f)
                curveToRelative(-0.43f, -3.27f, -3.23f, -5.86f, -6.53f, -6.05f)
                curveTo(13.27f, 3.0f, 13.14f, 3.0f, 13.0f, 3.0f)
                curveTo(9.47f, 3.0f, 6.57f, 5.61f, 6.08f, 9.0f)
                lineToRelative(-1.93f, 3.48f)
                curveTo(3.74f, 13.14f, 4.22f, 14.0f, 5.0f, 14.0f)
                horizontalLineToRelative(1.0f)
                verticalLineToRelative(2.0f)
                curveToRelative(0.0f, 1.1f, 0.9f, 2.0f, 2.0f, 2.0f)
                horizontalLineToRelative(1.0f)
                verticalLineToRelative(3.0f)
                horizontalLineToRelative(7.0f)
                verticalLineToRelative(-4.68f)
                curveTo(18.62f, 15.07f, 20.35f, 12.24f, 19.94f, 9.06f)
                close()
                moveTo(14.89f, 14.63f)
                lineTo(14.0f, 15.05f)
                verticalLineTo(19.0f)
                horizontalLineToRelative(-3.0f)
                verticalLineToRelative(-3.0f)
                horizontalLineTo(8.0f)
                verticalLineToRelative(-4.0f)
                horizontalLineTo(6.7f)
                lineToRelative(1.33f, -2.33f)
                curveTo(8.21f, 7.06f, 10.35f, 5.0f, 13.0f, 5.0f)
                curveToRelative(2.76f, 0.0f, 5.0f, 2.24f, 5.0f, 5.0f)
                curveTo(18.0f, 12.09f, 16.71f, 13.88f, 14.89f, 14.63f)
                close()
            }
        }


        // Feather-style stroke glyphs for tool headers missing a
        // faithful Material match (mockup u-icon set): file-text,
        // terminal prompt, code brackets.
        val FileText: ImageVector by lazy {
            aragentStrokeIcon("Outlined.FileText") {
                moveTo(14.0f, 2.0f)
                lineTo(6.0f, 2.0f)
                curveToRelative(-1.1f, 0.0f, -2.0f, 0.9f, -2.0f, 2.0f)
                verticalLineToRelative(16.0f)
                curveToRelative(0.0f, 1.1f, 0.9f, 2.0f, 2.0f, 2.0f)
                horizontalLineToRelative(12.0f)
                curveToRelative(1.1f, 0.0f, 2.0f, -0.9f, 2.0f, -2.0f)
                verticalLineToRelative(-8.0f)
                lineTo(14.0f, 2.0f)
                close()
                moveTo(14.0f, 2.0f)
                lineTo(14.0f, 8.0f)
                horizontalLineToRelative(6.0f)
                lineTo(14.0f, 2.0f)
            }
        }

        val TerminalPrompt: ImageVector by lazy {
            aragentStrokeIcon("Outlined.TerminalPrompt") {
                moveTo(4.0f, 17.0f)
                lineTo(10.0f, 11.0f)
                lineTo(4.0f, 5.0f)
                moveTo(12.0f, 19.0f)
                horizontalLineToRelative(8.0f)
            }
        }

        val CodeBrackets: ImageVector by lazy {
            aragentStrokeIcon("Outlined.CodeBrackets") {
                moveTo(16.0f, 18.0f)
                lineTo(22.0f, 12.0f)
                lineTo(16.0f, 6.0f)
                moveTo(8.0f, 6.0f)
                lineTo(2.0f, 12.0f)
                lineTo(8.0f, 18.0f)
            }
        }

        // Feather-style stroke glyphs traced from the PR-D mockup
        // SVG set (MIT, per pr-d-assets-sourcing): pencil line,
        // play triangle, plain check, search lens, download, trash.
        val Pencil: ImageVector by lazy {
            aragentStrokeIcon("Outlined.Pencil") {
                moveTo(12.0f, 20.0f)
                horizontalLineToRelative(9.0f)
                moveTo(16.5f, 3.5f)
                curveToRelative(-0.53f, -0.53f, -1.24f, -0.82f, -2.0f, -0.82f)
                curveToRelative(-0.76f, 0.0f, -1.47f, 0.29f, -2.0f, 0.82f)
                lineToRelative(-8.5f, 9.5f)
                lineToRelative(-2.0f, 5.5f)
                lineToRelative(5.5f, -2.0f)
                lineToRelative(9.5f, -9.5f)
                curveToRelative(0.53f, -0.53f, 0.82f, -1.24f, 0.82f, -2.0f)
                curveToRelative(0.0f, -0.76f, -0.29f, -1.47f, -0.82f, -2.0f)
                close()
            }
        }

        // Owner-directed tool glyphs (stroke, Feather set): folder
        // outline, search+A (find), globe+download (web_fetch),
        // double pencil (apply_patch), A+pencil (ast_edit),
        // wrench+question (unknown fallback), wrap-text (full view).
        val FolderStroke: ImageVector by lazy {
            aragentStrokeIcon("Outlined.FolderStroke") {
                moveTo(3.0f, 7.0f)
                curveToRelative(0.0f, -1.1f, 0.9f, -2.0f, 2.0f, -2.0f)
                horizontalLineToRelative(4.0f)
                lineToRelative(2.0f, 2.0f)
                horizontalLineToRelative(8.0f)
                curveToRelative(1.1f, 0.0f, 2.0f, 0.9f, 2.0f, 2.0f)
                verticalLineToRelative(9.0f)
                curveToRelative(0.0f, 1.1f, -0.9f, 2.0f, -2.0f, 2.0f)
                horizontalLineTo(5.0f)
                curveToRelative(-1.1f, 0.0f, -2.0f, -0.9f, -2.0f, -2.0f)
                close()
            }
        }

        val FindLetter: ImageVector by lazy {
            aragentStrokeIcon("Outlined.FindLetter") {
                moveTo(11.0f, 19.0f)
                curveTo(15.42f, 19.0f, 19.0f, 15.42f, 19.0f, 11.0f)
                curveTo(19.0f, 6.58f, 15.42f, 3.0f, 11.0f, 3.0f)
                curveTo(6.58f, 3.0f, 3.0f, 6.58f, 3.0f, 11.0f)
                curveTo(3.0f, 15.42f, 6.58f, 19.0f, 11.0f, 19.0f)
                close()
                moveTo(21.0f, 21.0f)
                lineTo(16.65f, 16.65f)
                moveTo(8.0f, 14.0f)
                lineTo(11.0f, 8.0f)
                lineTo(14.0f, 14.0f)
                moveTo(9.2f, 12.0f)
                horizontalLineToRelative(3.6f)
            }
        }

        val GlobeDownload: ImageVector by lazy {
            aragentStrokeIcon("Outlined.GlobeDownload") {
                moveTo(12.0f, 2.0f)
                curveTo(17.52f, 2.0f, 22.0f, 6.48f, 22.0f, 12.0f)
                curveTo(22.0f, 17.52f, 17.52f, 22.0f, 12.0f, 22.0f)
                curveTo(6.48f, 22.0f, 2.0f, 17.52f, 2.0f, 12.0f)
                curveTo(2.0f, 6.48f, 6.48f, 2.0f, 12.0f, 2.0f)
                close()
                moveTo(2.0f, 12.0f)
                horizontalLineToRelative(20.0f)
                moveTo(12.0f, 2.0f)
                curveToRelative(2.67f, 2.67f, 4.0f, 6.0f, 4.0f, 10.0f)
                curveToRelative(0.0f, 4.0f, -1.33f, 7.33f, -4.0f, 10.0f)
                curveToRelative(-2.67f, -2.67f, -4.0f, -6.0f, -4.0f, -10.0f)
                curveToRelative(0.0f, -4.0f, 1.33f, -7.33f, 4.0f, -10.0f)
                close()
                moveTo(12.0f, 13.0f)
                verticalLineToRelative(7.0f)
                moveTo(9.0f, 17.0f)
                lineToRelative(3.0f, 3.0f)
                lineToRelative(3.0f, -3.0f)
            }
        }

        val DoublePencil: ImageVector by lazy {
            aragentStrokeIcon("Outlined.DoublePencil") {
                moveTo(12.0f, 3.0f)
                lineTo(15.0f, 6.0f)
                lineTo(7.5f, 13.5f)
                lineTo(4.0f, 14.0f)
                lineTo(4.5f, 10.5f)
                close()
                moveTo(19.0f, 4.5f)
                lineTo(21.5f, 7.0f)
                lineTo(15.0f, 13.5f)
                lineTo(12.5f, 14.0f)
                lineTo(13.0f, 11.5f)
                close()
                moveTo(16.0f, 7.5f)
                lineTo(18.5f, 10.0f)
            }
        }

        val LetterPencil: ImageVector by lazy {
            aragentStrokeIcon("Outlined.LetterPencil") {
                moveTo(3.0f, 4.0f)
                curveToRelative(0.0f, -1.1f, 0.9f, -2.0f, 2.0f, -2.0f)
                horizontalLineToRelative(14.0f)
                verticalLineToRelative(18.0f)
                horizontalLineToRelative(-16.0f)
                close()
                moveTo(7.0f, 16.0f)
                lineTo(10.0f, 6.0f)
                lineTo(13.0f, 16.0f)
                moveTo(8.2f, 12.0f)
                horizontalLineToRelative(3.6f)
                moveTo(14.0f, 20.5f)
                lineTo(16.2f, 20.2f)
                lineTo(20.8f, 15.6f)
                lineTo(19.0f, 13.7f)
                lineTo(14.4f, 18.3f)
                close()
            }
        }

        val WrenchQuestion: ImageVector by lazy {
            aragentStrokeIcon("Outlined.WrenchQuestion") {
                moveTo(15.0f, 3.0f)
                lineTo(20.0f, 8.0f)
                lineTo(9.5f, 18.5f)
                curveToRelative(-1.0f, 1.0f, -2.6f, 1.0f, -3.6f, 0.0f)
                curveToRelative(-1.0f, -1.0f, -1.0f, -2.6f, 0.0f, -3.6f)
                lineToRelative(9.5f, -9.5f)
                moveTo(17.0f, 6.0f)
                lineTo(19.5f, 8.5f)
                moveTo(17.5f, 4.5f)
                curveToRelative(1.5f, 0.2f, 2.8f, 1.5f, 3.0f, 3.0f)
                curveToRelative(0.2f, 1.2f, -0.3f, 2.0f, -1.2f, 2.9f)
                lineTo(19.0f, 12.0f)
                curveToRelative(-0.4f, 0.4f, -1.1f, 0.4f, -1.6f, 0.0f)
                curveToRelative(-0.5f, -0.5f, -0.5f, -1.2f, 0.0f, -1.6f)
                moveTo(18.0f, 15.0f)
                lineTo(18.1f, 15.1f)
            }
        }

        val WrapText: ImageVector by lazy {
            aragentStrokeIcon("Outlined.WrapText") {
                moveTo(3.0f, 5.0f)
                horizontalLineToRelative(13.0f)
                moveTo(3.0f, 9.5f)
                horizontalLineToRelative(7.0f)
                curveToRelative(0.0f, 2.5f, 2.0f, 4.5f, 4.5f, 4.5f)
                horizontalLineToRelative(2.5f)
                lineToRelative(0.5f, 3.0f)
                lineToRelative(3.0f, 3.0f)
                lineToRelative(3.0f, -3.0f)
                moveTo(3.0f, 14.0f)
                horizontalLineToRelative(13.0f)
                moveTo(3.0f, 20.0f)
                horizontalLineToRelative(10.0f)
            }
        }

        val Plus: ImageVector by lazy {
            aragentStrokeIcon("Outlined.Plus") {
                moveTo(12.0f, 5.0f)
                verticalLineToRelative(14.0f)
                moveTo(5.0f, 12.0f)
                horizontalLineToRelative(14.0f)
            }
        }

        val Refresh: ImageVector by lazy {
            aragentIcon("Outlined.Refresh") {
                moveTo(17.65f, 6.35f)
                curveToRelative(-1.45f, -1.45f, -3.44f, -2.35f, -5.65f, -2.35f)
                curveToRelative(-4.42f, 0.0f, -8.0f, 3.58f, -8.0f, 8.0f)
                reflectiveCurveToRelative(3.58f, 8.0f, 8.0f, 8.0f)
                curveToRelative(3.73f, 0.0f, 6.84f, -2.55f, 7.73f, -6.0f)
                horizontalLineToRelative(-2.08f)
                curveToRelative(-0.82f, 2.33f, -3.04f, 4.0f, -5.65f, 4.0f)
                curveToRelative(-3.31f, 0.0f, -6.0f, -2.69f, -6.0f, -6.0f)
                reflectiveCurveToRelative(2.69f, -6.0f, 6.0f, -6.0f)
                curveToRelative(1.66f, 0.0f, 3.14f, 0.69f, 4.22f, 1.78f)
                lineTo(13.0f, 11.0f)
                horizontalLineToRelative(7.0f)
                verticalLineToRelative(-7.0f)
                lineToRelative(-2.35f, 2.35f)
                close()
            }
        }
        val Router: ImageVector by lazy {
            aragentIcon("Outlined.Router") {
                moveTo(16.0f, 4.2f)
                curveToRelative(1.5f, 0.0f, 3.0f, 0.6f, 4.2f, 1.7f)
                lineToRelative(0.8f, -0.8f)
                curveTo(19.6f, 3.7f, 17.8f, 3.0f, 16.0f, 3.0f)
                reflectiveCurveToRelative(-3.6f, 0.7f, -5.0f, 2.1f)
                lineToRelative(0.8f, 0.8f)
                curveTo(13.0f, 4.8f, 14.5f, 4.2f, 16.0f, 4.2f)
                close()
                moveTo(12.7f, 6.7f)
                lineToRelative(0.8f, 0.8f)
                curveToRelative(0.7f, -0.7f, 1.6f, -1.0f, 2.5f, -1.0f)
                reflectiveCurveToRelative(1.8f, 0.3f, 2.5f, 1.0f)
                lineToRelative(0.8f, -0.8f)
                curveToRelative(-0.9f, -0.9f, -2.1f, -1.4f, -3.3f, -1.4f)
                reflectiveCurveToRelative(-2.4f, 0.5f, -3.3f, 1.4f)
                close()
                moveTo(19.0f, 13.0f)
                horizontalLineToRelative(-2.0f)
                lineTo(17.0f, 9.0f)
                horizontalLineToRelative(-2.0f)
                verticalLineToRelative(4.0f)
                lineTo(5.0f, 13.0f)
                curveToRelative(-1.1f, 0.0f, -2.0f, 0.9f, -2.0f, 2.0f)
                verticalLineToRelative(4.0f)
                curveToRelative(0.0f, 1.1f, 0.9f, 2.0f, 2.0f, 2.0f)
                horizontalLineToRelative(14.0f)
                curveToRelative(1.1f, 0.0f, 2.0f, -0.9f, 2.0f, -2.0f)
                verticalLineToRelative(-4.0f)
                curveToRelative(0.0f, -1.1f, -0.9f, -2.0f, -2.0f, -2.0f)
                close()
                moveTo(19.0f, 19.0f)
                lineTo(5.0f, 19.0f)
                verticalLineToRelative(-4.0f)
                horizontalLineToRelative(14.0f)
                verticalLineToRelative(4.0f)
                close()
                moveTo(6.0f, 16.0f)
                horizontalLineToRelative(2.0f)
                verticalLineToRelative(2.0f)
                lineTo(6.0f, 18.0f)
                close()
                moveTo(9.5f, 16.0f)
                horizontalLineToRelative(2.0f)
                verticalLineToRelative(2.0f)
                horizontalLineToRelative(-2.0f)
                close()
                moveTo(13.0f, 16.0f)
                horizontalLineToRelative(2.0f)
                verticalLineToRelative(2.0f)
                horizontalLineToRelative(-2.0f)
                close()
            }
        }

        val Pause: ImageVector by lazy {
            aragentIcon("Outlined.Pause") {
                moveTo(6.0f, 19.0f)
                horizontalLineToRelative(4.0f)
                verticalLineTo(5.0f)
                horizontalLineTo(6.0f)
                verticalLineToRelative(14.0f)
                close()
                moveTo(14.0f, 5.0f)
                verticalLineToRelative(14.0f)
                horizontalLineToRelative(4.0f)
                verticalLineTo(5.0f)
                horizontalLineToRelative(-4.0f)
                close()
            }
        }

        val Security: ImageVector by lazy {
            aragentIcon("Outlined.Security") {
                moveTo(12.0f, 1.0f)
                lineTo(3.0f, 5.0f)
                verticalLineToRelative(6.0f)
                curveToRelative(0.0f, 5.55f, 3.84f, 10.74f, 9.0f, 12.0f)
                curveToRelative(5.16f, -1.26f, 9.0f, -6.45f, 9.0f, -12.0f)
                lineTo(21.0f, 5.0f)
                lineToRelative(-9.0f, -4.0f)
                close()
                moveTo(12.0f, 11.99f)
                horizontalLineToRelative(7.0f)
                curveToRelative(-0.53f, 4.12f, -3.28f, 7.79f, -7.0f, 8.94f)
                lineTo(12.0f, 12.0f)
                lineTo(5.0f, 12.0f)
                lineTo(5.0f, 6.3f)
                lineToRelative(7.0f, -3.11f)
                verticalLineToRelative(8.8f)
                close()
            }
        }


        val Share: ImageVector by lazy {
            aragentIcon("Outlined.Share") {
                moveTo(18.0f, 16.08f)
                curveToRelative(-0.76f, 0.0f, -1.44f, 0.3f, -1.96f, 0.77f)
                lineTo(8.91f, 12.7f)
                curveToRelative(0.05f, -0.23f, 0.09f, -0.46f, 0.09f, -0.7f)
                reflectiveCurveToRelative(-0.04f, -0.47f, -0.09f, -0.7f)
                lineToRelative(7.05f, -4.11f)
                curveToRelative(0.54f, 0.5f, 1.24f, 0.81f, 2.04f, 0.81f)
                curveToRelative(1.66f, 0.0f, 3.0f, -1.34f, 3.0f, -3.0f)
                reflectiveCurveToRelative(-1.34f, -3.0f, -3.0f, -3.0f)
                reflectiveCurveToRelative(-3.0f, 1.34f, -3.0f, 3.0f)
                curveToRelative(0.0f, 0.24f, 0.04f, 0.47f, 0.09f, 0.7f)
                lineTo(8.04f, 9.81f)
                curveToRelative(-0.54f, -0.5f, -1.25f, -0.81f, -2.04f, -0.81f)
                curveToRelative(-1.66f, 0.0f, -3.0f, 1.34f, -3.0f, 3.0f)
                reflectiveCurveToRelative(1.34f, 3.0f, 3.0f, 3.0f)
                curveToRelative(0.79f, 0.0f, 1.5f, -0.31f, 2.04f, -0.81f)
                lineToRelative(7.12f, 4.16f)
                curveToRelative(-0.05f, 0.21f, -0.08f, 0.43f, -0.08f, 0.65f)
                curveToRelative(0.0f, 1.61f, 1.31f, 2.92f, 2.92f, 2.92f)
                reflectiveCurveToRelative(2.92f, -1.31f, 2.92f, -2.92f)
                reflectiveCurveToRelative(-1.31f, -2.92f, -2.92f, -2.92f)
                close()
            }
        }
        val SmartToy: ImageVector by lazy {
            aragentIcon("Outlined.SmartToy") {
                moveTo(20.0f, 9.0f)
                verticalLineTo(7.0f)
                curveToRelative(0.0f, -1.1f, -0.9f, -2.0f, -2.0f, -2.0f)
                horizontalLineToRelative(-3.0f)
                curveToRelative(0.0f, -1.66f, -1.34f, -3.0f, -3.0f, -3.0f)
                reflectiveCurveTo(9.0f, 3.34f, 9.0f, 5.0f)
                horizontalLineTo(6.0f)
                curveTo(4.9f, 5.0f, 4.0f, 5.9f, 4.0f, 7.0f)
                verticalLineToRelative(2.0f)
                curveToRelative(-1.66f, 0.0f, -3.0f, 1.34f, -3.0f, 3.0f)
                reflectiveCurveToRelative(1.34f, 3.0f, 3.0f, 3.0f)
                verticalLineToRelative(4.0f)
                curveToRelative(0.0f, 1.1f, 0.9f, 2.0f, 2.0f, 2.0f)
                horizontalLineToRelative(12.0f)
                curveToRelative(1.1f, 0.0f, 2.0f, -0.9f, 2.0f, -2.0f)
                verticalLineToRelative(-4.0f)
                curveToRelative(1.66f, 0.0f, 3.0f, -1.34f, 3.0f, -3.0f)
                reflectiveCurveTo(21.66f, 9.0f, 20.0f, 9.0f)
                close()
                moveTo(18.0f, 19.0f)
                lineTo(6.0f, 19.0f)
                verticalLineTo(7.0f)
                horizontalLineToRelative(12.0f)
                verticalLineTo(19.0f)
                close()
                moveTo(9.0f, 13.0f)
                curveToRelative(-0.83f, 0.0f, -1.5f, -0.67f, -1.5f, -1.5f)
                reflectiveCurveTo(8.17f, 10.0f, 9.0f, 10.0f)
                reflectiveCurveToRelative(1.5f, 0.67f, 1.5f, 1.5f)
                reflectiveCurveTo(9.83f, 13.0f, 9.0f, 13.0f)
                close()
                moveTo(16.5f, 11.5f)
                curveToRelative(0.0f, 0.83f, -0.67f, 1.5f, -1.5f, 1.5f)
                reflectiveCurveToRelative(-1.5f, -0.67f, -1.5f, -1.5f)
                reflectiveCurveTo(14.17f, 10.0f, 15.0f, 10.0f)
                reflectiveCurveTo(16.5f, 10.67f, 16.5f, 11.5f)
                close()
                moveTo(8.0f, 15.0f)
                horizontalLineToRelative(8.0f)
                verticalLineToRelative(2.0f)
                horizontalLineTo(8.0f)
                verticalLineTo(15.0f)
                close()
            }
        }


        val SwapHorizontal: ImageVector by lazy {
            aragentIcon("Outlined.SwapHorizontal") {
                moveTo(6.99f, 11.0f)
                lineTo(3.0f, 15.0f)
                lineToRelative(3.99f, 4.0f)
                verticalLineToRelative(-3.0f)
                horizontalLineToRelative(7.01f)
                verticalLineToRelative(-2.0f)
                horizontalLineToRelative(-7.01f)
                verticalLineToRelative(-3.0f)
                close()
                moveTo(21.0f, 9.0f)
                lineToRelative(-3.99f, -4.0f)
                verticalLineToRelative(3.0f)
                horizontalLineToRelative(-7.01f)
                verticalLineToRelative(2.0f)
                horizontalLineToRelative(7.01f)
                verticalLineToRelative(3.0f)
                lineTo(21.0f, 9.0f)
                close()
            }
        }
        val Stop: ImageVector by lazy {
            aragentIcon("Outlined.Stop") {
                moveTo(16.0f, 8.0f)
                verticalLineToRelative(8.0f)
                horizontalLineTo(8.0f)
                verticalLineTo(8.0f)
                horizontalLineToRelative(8.0f)
                moveToRelative(2.0f, -2.0f)
                horizontalLineTo(6.0f)
                verticalLineToRelative(12.0f)
                horizontalLineToRelative(12.0f)
                verticalLineTo(6.0f)
                close()
            }
        }

        val Terminal: ImageVector by lazy {
            aragentIcon("Outlined.Terminal") {
                moveTo(20.0f, 4.0f)
                horizontalLineTo(4.0f)
                curveTo(2.89f, 4.0f, 2.0f, 4.9f, 2.0f, 6.0f)
                verticalLineToRelative(12.0f)
                curveToRelative(0.0f, 1.1f, 0.89f, 2.0f, 2.0f, 2.0f)
                horizontalLineToRelative(16.0f)
                curveToRelative(1.1f, 0.0f, 2.0f, -0.9f, 2.0f, -2.0f)
                verticalLineTo(6.0f)
                curveTo(22.0f, 4.9f, 21.11f, 4.0f, 20.0f, 4.0f)
                close()
                moveTo(20.0f, 18.0f)
                horizontalLineTo(4.0f)
                verticalLineTo(8.0f)
                horizontalLineToRelative(16.0f)
                verticalLineTo(18.0f)
                close()
                moveTo(18.0f, 17.0f)
                horizontalLineToRelative(-6.0f)
                verticalLineToRelative(-2.0f)
                horizontalLineToRelative(6.0f)
                verticalLineTo(17.0f)
                close()
                moveTo(7.5f, 17.0f)
                lineToRelative(-1.41f, -1.41f)
                lineTo(8.67f, 13.0f)
                lineToRelative(-2.59f, -2.59f)
                lineTo(7.5f, 9.0f)
                lineToRelative(4.0f, 4.0f)
                lineTo(7.5f, 17.0f)
                close()
            }
        }

        val Warning: ImageVector by lazy {
            aragentIcon("Outlined.Warning") {
                moveTo(1.0f, 21.0f)
                horizontalLineToRelative(22.0f)
                lineTo(12.0f, 2.0f)
                lineToRelative(-11.0f, 19.0f)
                close()
                moveTo(13.0f, 18.0f)
                horizontalLineToRelative(-2.0f)
                verticalLineToRelative(-2.0f)
                horizontalLineToRelative(2.0f)
                verticalLineToRelative(2.0f)
                close()
                moveTo(11.0f, 14.0f)
                horizontalLineToRelative(2.0f)
                verticalLineToRelative(-4.0f)
                horizontalLineToRelative(-2.0f)
                verticalLineToRelative(4.0f)
                close()
            }
        }

        // ATT-24 tool-meta pill glyphs (stroke, MatchRing family):
        // blank sheet, grep match entry, subject lines, memory chip.
        /** Blank sheet outline with a folded corner and no text lines,
         *  for file pills. */
        val FileSheet: ImageVector by lazy {
            aragentStrokeIcon("Outlined.FileSheet") {
                moveTo(14.0f, 3.0f)
                lineTo(5.0f, 3.0f)
                lineTo(5.0f, 21.0f)
                lineTo(19.0f, 21.0f)
                lineTo(19.0f, 9.0f)
                lineTo(14.0f, 3.0f)
                close()
                moveTo(14.0f, 3.0f)
                lineTo(14.0f, 9.0f)
                lineTo(19.0f, 9.0f)
            }
        }

        /** Empty circle at the top with an arrow entering it from
         *  below (tip 1 unit inside the bottom edge), for grep pills. */
        val GrepMatch: ImageVector by lazy {
            aragentStrokeIcon("Outlined.GrepMatch") {
                moveTo(12.0f, 4.0f)
                curveTo(
                    CENTER + GREP_MATCH_KAPPA, 4.0f,
                    17.0f, GREP_MATCH_CENTER_Y - GREP_MATCH_KAPPA,
                    17.0f, GREP_MATCH_CENTER_Y,
                )
                curveTo(
                    17.0f, GREP_MATCH_CENTER_Y + GREP_MATCH_KAPPA,
                    CENTER + GREP_MATCH_KAPPA, 14.0f,
                    CENTER, 14.0f,
                )
                curveTo(
                    CENTER - GREP_MATCH_KAPPA, 14.0f,
                    7.0f, GREP_MATCH_CENTER_Y + GREP_MATCH_KAPPA,
                    7.0f, GREP_MATCH_CENTER_Y,
                )
                curveTo(
                    7.0f, GREP_MATCH_CENTER_Y - GREP_MATCH_KAPPA,
                    CENTER - GREP_MATCH_KAPPA, 4.0f,
                    CENTER, 4.0f,
                )
                close()
                moveTo(12.0f, 21.0f)
                lineTo(12.0f, 13.0f)
                moveTo(9.0f, 16.0f)
                lineTo(12.0f, 13.0f)
                lineTo(15.0f, 16.0f)
            }
        }

        /** Three horizontal subject lines for subject pills. */
        val SubjectLines: ImageVector by lazy {
            aragentStrokeIcon("Outlined.SubjectLines") {
                moveTo(4.0f, 6.0f)
                horizontalLineToRelative(16.0f)
                moveTo(4.0f, 12.0f)
                horizontalLineToRelative(16.0f)
                moveTo(4.0f, 18.0f)
                horizontalLineToRelative(16.0f)
            }
        }

        /** Chip outline with an inner square and three pins per side
         *  for memory pills; pins span 3..21 like the MatchRing edge. */
        val MemoryChip: ImageVector by lazy {
            aragentStrokeIcon("Outlined.MemoryChip") {
                moveTo(8.0f, 6.0f)
                lineTo(16.0f, 6.0f)
                curveToRelative(1.1f, 0.0f, 2.0f, 0.9f, 2.0f, 2.0f)
                verticalLineToRelative(8.0f)
                curveToRelative(0.0f, 1.1f, -0.9f, 2.0f, -2.0f, 2.0f)
                horizontalLineToRelative(-8.0f)
                curveToRelative(-1.1f, 0.0f, -2.0f, -0.9f, -2.0f, -2.0f)
                verticalLineToRelative(-8.0f)
                curveToRelative(0.0f, -1.1f, 0.9f, -2.0f, 2.0f, -2.0f)
                close()
                moveTo(9.0f, 9.0f)
                lineTo(15.0f, 9.0f)
                lineTo(15.0f, 15.0f)
                lineTo(9.0f, 15.0f)
                close()
                moveTo(9.0f, 3.0f)
                lineTo(9.0f, 6.0f)
                moveTo(12.0f, 3.0f)
                lineTo(12.0f, 6.0f)
                moveTo(15.0f, 3.0f)
                lineTo(15.0f, 6.0f)
                moveTo(9.0f, 21.0f)
                lineTo(9.0f, 18.0f)
                moveTo(12.0f, 21.0f)
                lineTo(12.0f, 18.0f)
                moveTo(15.0f, 21.0f)
                lineTo(15.0f, 18.0f)
                moveTo(3.0f, 9.0f)
                lineTo(6.0f, 9.0f)
                moveTo(3.0f, 12.0f)
                lineTo(6.0f, 12.0f)
                moveTo(3.0f, 15.0f)
                lineTo(6.0f, 15.0f)
                moveTo(21.0f, 9.0f)
                lineTo(18.0f, 9.0f)
                moveTo(21.0f, 12.0f)
                lineTo(18.0f, 12.0f)
                moveTo(21.0f, 15.0f)
                lineTo(18.0f, 15.0f)
            }
        }
    }
}

private inline fun aragentIcon(
    name: String,
    autoMirror: Boolean = false,
    pathBuilder: PathBuilder.() -> Unit,
): ImageVector = ImageVector.Builder(
    name = name,
    defaultWidth = 24.dp,
    defaultHeight = 24.dp,
    viewportWidth = 24f,
    viewportHeight = 24f,
    autoMirror = autoMirror,
).apply {
    path(fill = SolidColor(Color.Black)) { pathBuilder() }
}.build()

/** Hairline stroke for the custom diagnostic glyph family. */
private const val THIN_STROKE_WIDTH = 1.5f

/** ServerStack first block top in the 24x24 viewport. */
private const val SERVER_FIRST_TOP = 3.5f

/** ServerStack block pitch (block height 4.5 + gap 1.75). */
private const val SERVER_PITCH = 6.25f

/** ServerStack block count. */
private const val SERVER_BLOCKS = 3

/** Rounded-rect contour (top-left corner, size, corner radius) for
 *  stroke icons; starts a new subpath at the top edge. */
private fun PathBuilder.roundRectPath(x: Float, y: Float, w: Float, h: Float, r: Float) {
    val c = r * ROUND_RECT_KAPPA
    moveTo(x + r, y)
    lineTo(x + w - r, y)
    curveTo(x + w - r + c, y, x + w, y + r - c, x + w, y + r)
    lineTo(x + w, y + h - r)
    curveTo(x + w, y + h - r + c, x + w - r + c, y + h, x + w - r, y + h)
    lineTo(x + r, y + h)
    curveTo(x + r - c, y + h, x, y + h - r + c, x, y + h - r)
    lineTo(x, y + r)
    curveTo(x, y + r - c, x + r - c, y, x + r, y)
    close()
}

/** Cubic Bezier control offset factor approximating a quarter circle. */
private const val ROUND_RECT_KAPPA = 0.5523f

private inline fun aragentStrokeIcon(
    name: String,
    autoMirror: Boolean = false,
    strokeWidth: Float = 2f,
    pathBuilder: PathBuilder.() -> Unit,
): ImageVector = ImageVector.Builder(
    name = name,
    defaultWidth = 24.dp,
    defaultHeight = 24.dp,
    viewportWidth = 24f,
    viewportHeight = 24f,
    autoMirror = autoMirror,
).apply {
    path(
        fill = null,
        stroke = SolidColor(Color.Black),
        strokeLineWidth = strokeWidth,
        strokeLineCap = StrokeCap.Round,
        strokeLineJoin = StrokeJoin.Round,
    ) { pathBuilder() }
}.build()

/** Center of the 24x24 icon viewport used by [AragentIcons.Outlined.MatchRing]. */
private const val CENTER = 12.0f

/** GrepMatch circle center Y in the 24x24 viewport (radius 5). */
private const val GREP_MATCH_CENTER_Y = 9.0f

/** GrepMatch kappa offset: radius 5 * 0.5523 ≈ 2.76. */
private const val GREP_MATCH_KAPPA = 2.76f

/** Radius of the MatchRing center dot in viewport units. */
private const val DOT_RADIUS = 3.0f

/** Bezier kappa for approximating a circle arc (4 * (sqrt(2) - 1) / 3). */
private const val KAPPA = 0.5523f

/** Ring edge offset from the viewport center (12 - 9) for the 24-unit icons. */
private const val RING_EDGE = 21.0f

/** Near ring edge (12 - 9) on the kappa side. */
private const val EDGE = 3.0f

/** Inside ring kappa point (CENTER + 9 * KAPPA approx) for the ring path. */
private const val RING_KAPPA_EDGE = 16.97f

/** Center kappa point for the ring path. */
private const val RING_KAPPA_CENTER = 16.97f

/** Far inside ring kappa point. */
private const val RING_KAPPA_EDGE_FAR = 7.03f

/** Full width span of the 24-unit viewport icon (21 - 3). */
private const val VIEWPORT_SPAN = 18.0f

/** Horizontal bulge of the globe meridian from the center line. */
private const val GLOBE_MERIDIAN_OFFSET = 2.34f

/** Negative meridian bulge. */
private const val GLOBE_MERIDIAN_OFFSET_NEG = -2.34f

/** Vertical step of the meridian bezier control points. */
private const val GLOBE_MERIDIAN_STEP = 2.68f

/** Negative meridian step. */
private const val GLOBE_MERIDIAN_STEP_NEG = -2.68f

/** Vertical extent of the meridian control points. */
private const val GLOBE_MERIDIAN_TOP = 5.86f

/** X start of the help hook arc. */
private const val HELP_HOOK_START_X = 9.09f

/** Y start of the help hook arc. */
private const val HELP_HOOK_START_Y = 9.0f

/** First vertical control offset of the help hook. */
private const val HELP_HOOK_DY1 = -1.66f

/** First horizontal control offset of the help hook. */
private const val HELP_HOOK_DX1 = 1.34f

/** Second vertical control offset of the help hook. */
private const val HELP_HOOK_DY2 = -3.0f

/** Horizontal extent first segment of the help hook. */
private const val HELP_HOOK_DX2 = 1.65f

/** Vertical control third segment of the help hook. */
private const val HELP_HOOK_DY3 = 1.34f

/** Horizontal control third segment. */
private const val HELP_HOOK_DX3 = 3.0f

/** Vertical extent third segment. */
private const val HELP_HOOK_DY4 = 2.0f

/** Vertical control fourth segment. */
private const val HELP_HOOK_DY5 = 3.0f

/** Y of the help dot below center. */
private const val HELP_DOT_Y = 16.5f

/** Y epsilon for the help dot stroke. */
private const val HELP_DOT_Y_EPS = 16.51f

/** Left spine x of the git branch fork. */
private const val BRANCH_LEFT_X = 6.0f

/** Right spine x of the git branch fork. */
private const val BRANCH_RIGHT_X = 18.0f

/** Top y of the right branch spine. */
private const val BRANCH_RIGHT_TOP = 6.0f

/** Length of the left branch spine. */
private const val BRANCH_SPINE_LEN = 12.0f

/** Vertical control of the branch arm curve. */
private const val BRANCH_CURVE_DY = 2.76f

/** Negative horizontal control of the branch arm curve. */
private const val BRANCH_CURVE_DX_NEG = -2.24f

/** Negative arm run of the branch fork. */
private const val BRANCH_ARM_LEN_NEG = -7.0f

/** Node arc negative vertical control. */
private const val BRANCH_NODE_DY_NEG = -1.1f

/** Node arc horizontal control. */
private const val BRANCH_NODE_DX = 0.9f

/** Node arc second horizontal control. */
private const val BRANCH_NODE_DX2 = 1.1f

/** Node arc vertical control. */
private const val BRANCH_NODE_DY = 0.9f

/** Node arc second vertical extent. */
private const val BRANCH_NODE_DY2 = 2.0f

/** Node bottom y of the branch glyph. */
private const val BRANCH_NODE_Y = 7.1f

/** Node x/ey of the left node arc end. */
private const val BRANCH_NODE_X = 6.9f

/** Node x of the right node arc end. */
private const val BRANCH_NODE_X_R = 18.9f

/** Node end y of the branch glyph. */
private const val BRANCH_NODE_Y2 = 8.0f
