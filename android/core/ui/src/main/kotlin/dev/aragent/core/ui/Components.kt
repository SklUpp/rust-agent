package dev.aragent.core.ui

import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.background
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.RowScope
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.Icon
import androidx.compose.material3.LocalContentColor
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.minimumInteractiveComponentSize
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp

/** Pill used for status, filters and metadata; one definition for all screens. */
@Composable
fun AragentPill(
    text: String,
    modifier: Modifier = Modifier,
    leading: (@Composable () -> Unit)? = null,
    container: Color = MaterialTheme.colorScheme.surfaceContainerHigh,
    contentColor: Color = MaterialTheme.colorScheme.onSurfaceVariant,
    onClick: (() -> Unit)? = null,
) {
    val clickModifier = if (onClick != null) {
        Modifier
            .minimumInteractiveComponentSize()
            .clip(CircleShape)
            .combinedClickable(onClick = onClick)
    } else {
        Modifier.clip(CircleShape)
    }
    Row(
        modifier = modifier
            .then(clickModifier)
            .background(container, CircleShape)
            .padding(horizontal = AragentSpacingTokens.md, vertical = AragentSpacingTokens.xs),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(AragentSpacingTokens.xs),
    ) {
        leading?.invoke()
        Text(
            text = text,
            style = MaterialTheme.typography.labelMedium,
            color = contentColor,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
    }
}

/** Colour-only status marker that still exposes its state to accessibility. */
@Composable
fun StatusDot(
    color: Color,
    modifier: Modifier = Modifier,
    description: String? = null,
) {
    Box(
        modifier = modifier
            .size(8.dp)
            .clip(CircleShape)
            .background(color)
            .then(
                if (description == null) {
                    Modifier
                } else {
                    Modifier.semantics { contentDescription = description }
                },
            ),
    )
}

/** The one sheet/group section-header style: titleSmall on onSurfaceVariant.
 *  Used by sheet sections, session group headers and [SectionHeader]. */
@Composable
fun SheetSectionHeader(
    title: String,
    modifier: Modifier = Modifier,
) {
    Text(
        text = title,
        style = MaterialTheme.typography.titleSmall,
        color = MaterialTheme.colorScheme.onSurfaceVariant,
        maxLines = 1,
        overflow = TextOverflow.Ellipsis,
        modifier = modifier,
    )
}

/** Group heading with optional supporting line and trailing actions. */
@Composable
fun SectionHeader(
    title: String,
    modifier: Modifier = Modifier,
    subtitle: String? = null,
    actions: (@Composable RowScope.() -> Unit)? = null,
) {
    Row(
        modifier = modifier
            .fillMaxWidth()
            .padding(
                horizontal = AragentSpacingTokens.lg,
                vertical = AragentSpacingTokens.sm,
            ),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(AragentSpacingTokens.sm),
    ) {
        Column(modifier = Modifier.weight(1f)) {
            SheetSectionHeader(title = title)
            if (subtitle != null) {
                Text(
                    text = subtitle,
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    maxLines = 2,
                    overflow = TextOverflow.Ellipsis,
                )
            }
        }
        actions?.invoke(this)
    }
}

/**
 * Standard list row: 56 dp minimum, 48 dp touch target, selection semantics and
 * an optional long-press affordance whose action stays discoverable via a
 * trailing menu in callers.
 */
@OptIn(ExperimentalFoundationApi::class)
@Composable
fun ListRowItem(
    title: String,
    modifier: Modifier = Modifier,
    leading: (@Composable () -> Unit)? = null,
    subtitle: String? = null,
    meta: String? = null,
    trailing: (@Composable RowScope.() -> Unit)? = null,
    selected: Boolean = false,
    enabled: Boolean = true,
    onClick: (() -> Unit)? = null,
    onLongClick: (() -> Unit)? = null,
) {
    val clickable = onClick != null || onLongClick != null
    val rowSelected = selected
    Row(
        modifier = modifier
            .fillMaxWidth()
            .heightIn(min = AragentDimensTokens.row)
            .clip(MaterialTheme.shapes.medium)
            .background(
                if (selected) MaterialTheme.colorScheme.secondaryContainer else Color.Transparent,
            )
            .then(
                if (clickable) {
                    Modifier.combinedClickable(
                        enabled = enabled,
                        onClick = onClick ?: {},
                        onLongClick = onLongClick,
                    )
                } else {
                    Modifier
                },
            )
            .padding(
                horizontal = AragentSpacingTokens.lg,
                vertical = AragentSpacingTokens.sm,
            )
            .semantics {
                if (clickable) role = Role.Button
                this.selected = rowSelected
            },
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(AragentSpacingTokens.md),
    ) {
        leading?.invoke()
        Column(modifier = Modifier.weight(1f)) {
            Text(
                text = title,
                style = MaterialTheme.typography.bodyLarge,
                color = if (enabled) {
                    MaterialTheme.colorScheme.onSurface
                } else {
                    MaterialTheme.colorScheme.onSurfaceVariant
                },
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            if (subtitle != null) {
                Text(
                    text = subtitle,
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    maxLines = 2,
                    overflow = TextOverflow.Ellipsis,
                )
            }
            if (meta != null) {
                Text(
                    text = meta,
                    style = MaterialTheme.typography.labelSmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
        }
        trailing?.invoke(this)
    }
}

/** Sheet/dialog action row (icon + label) shared by every feature module. */
@Composable
fun ActionRow(
    icon: ImageVector,
    label: String,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
    enabled: Boolean = true,
    destructive: Boolean = false,
) {
    Row(
        modifier = modifier
            .fillMaxWidth()
            .heightIn(min = AragentDimensTokens.row)
            .minimumInteractiveComponentSize()
            .clip(MaterialTheme.shapes.medium)
            .combinedClickable(enabled = enabled, onClick = onClick)
            .padding(horizontal = AragentSpacingTokens.lg, vertical = AragentSpacingTokens.sm)
            .semantics { role = Role.Button },
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(AragentSpacingTokens.md),
    ) {
        Icon(
            imageVector = icon,
            contentDescription = null,
            tint = if (destructive) {
                MaterialTheme.colorScheme.error
            } else {
                MaterialTheme.colorScheme.onSurfaceVariant
            },
        )
        Text(
            text = label,
            style = MaterialTheme.typography.bodyLarge,
            color = when {
                !enabled -> MaterialTheme.colorScheme.onSurfaceVariant
                destructive -> MaterialTheme.colorScheme.error
                else -> MaterialTheme.colorScheme.onSurface
            },
        )
    }
}

/**
 * Shared dropdown-menu row over [DropdownMenuItem]: colours, content
 * padding and min height stay at Material 3 defaults (no overrides), so
 * a row renders pixel-identically to a bare DropdownMenuItem. The label
 * is capped at one line; [destructive] paints label and icon in error
 * (label keeps the error colour even while disabled, matching the
 * inline delete row this replaces). [icon], when present, uses the
 * menu-item precedent: onSurfaceVariant tint at iconMd.
 */
@Composable
fun AragentMenuItem(
    text: String,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
    icon: ImageVector? = null,
    trailing: (@Composable () -> Unit)? = null,
    enabled: Boolean = true,
    destructive: Boolean = false,
) {
    DropdownMenuItem(
        text = {
            Text(
                text = text,
                color = if (destructive) {
                    MaterialTheme.colorScheme.error
                } else {
                    LocalContentColor.current
                },
                maxLines = 1,
            )
        },
        onClick = onClick,
        modifier = modifier,
        enabled = enabled,
        leadingIcon = icon?.let { vector ->
            @Composable {
                Icon(
                    imageVector = vector,
                    contentDescription = null,
                    tint = if (destructive) {
                        MaterialTheme.colorScheme.error
                    } else {
                        MaterialTheme.colorScheme.onSurfaceVariant
                    },
                    modifier = Modifier.size(AragentDimensTokens.iconMd),
                )
            }
        },
        trailingIcon = trailing,
    )
}

/** Which chevron an [ExpandableSection] header renders. */
enum class ExpandableChevronVariant {
    /** Shell-owned ExpandLess/ExpandMore icon (iconMd) after [content]. */
    Full,

    /** No shell chevron; the caller renders any trailing glyph itself. */
    Hidden,
}

/**
 * Shared expandable-header row: a touch-target-minimum clickable Row with
 * [content] slots and, for [ExpandableChevronVariant.Full], the
 * ExpandLess/ExpandMore chevron. Per-site chrome (clip, weight,
 * fillMaxWidth) rides in [modifier] BEFORE the shell's height/clickable,
 * which preserves each adopter's original modifier order; [contentPadding]
 * lands after the click (ripple covers it) exactly as at the TurnDigest
 * header. Body expansion animation stays with callers (FoldVisibility /
 * plain if) — this shell owns only the header row.
 */
@Composable
fun ExpandableSection(
    expanded: Boolean,
    onToggle: () -> Unit,
    modifier: Modifier = Modifier,
    chevronVariant: ExpandableChevronVariant = ExpandableChevronVariant.Full,
    chevronTint: Color = MaterialTheme.colorScheme.onSurfaceVariant,
    chevronContentDescription: String? = null,
    stateDescription: String? = null,
    contentPadding: PaddingValues = PaddingValues(0.dp),
    horizontalArrangement: Arrangement.Horizontal = Arrangement.Start,
    content: @Composable RowScope.() -> Unit,
) {
    Row(
        modifier = modifier
            .heightIn(min = AragentDimensTokens.touchTarget)
            .clickable { onToggle() }
            .padding(contentPadding)
            .then(
                if (stateDescription != null) {
                    Modifier.semantics { this.stateDescription = stateDescription }
                } else {
                    Modifier
                },
            ),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = horizontalArrangement,
    ) {
        content()
        if (chevronVariant == ExpandableChevronVariant.Full) {
            Icon(
                imageVector = if (expanded) {
                    AragentIcons.Outlined.ExpandLess
                } else {
                    AragentIcons.Outlined.ExpandMore
                },
                contentDescription = chevronContentDescription,
                tint = chevronTint,
                modifier = Modifier.size(AragentDimensTokens.iconMd),
            )
        }
    }
}

/** Empty/loading/error triple that every data-backed screen must render. */
@Composable
fun ErrorStateCard(
    title: String,
    message: String,
    modifier: Modifier = Modifier,
    actionLabel: String? = null,
    onAction: (() -> Unit)? = null,
    actionIcon: ImageVector? = null,
) {
    Surface(
        modifier = modifier.fillMaxWidth(),
        shape = MaterialTheme.shapes.medium,
        color = MaterialTheme.colorScheme.errorContainer,
        contentColor = MaterialTheme.colorScheme.onErrorContainer,
    ) {
        Row(
            modifier = Modifier.padding(AragentSpacingTokens.lg),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(AragentSpacingTokens.sm),
        ) {
            Column(
                modifier = Modifier.weight(1f),
                verticalArrangement = Arrangement.spacedBy(AragentSpacingTokens.sm),
            ) {
                Text(text = title, style = MaterialTheme.typography.titleSmall)
                Text(text = message, style = MaterialTheme.typography.bodySmall)
                if (actionLabel != null && onAction != null && actionIcon == null) {
                    FilledTonalButton(onClick = onAction) { Text(actionLabel) }
                }
            }
            if (actionLabel != null && onAction != null && actionIcon != null) {
                androidx.compose.material3.IconButton(onClick = onAction) {
                    androidx.compose.material3.Icon(
                        imageVector = actionIcon,
                        contentDescription = actionLabel,
                    )
                }
            }
        }
    }
}

@Composable
fun LoadingRow(
    label: String = "Loading…",
    modifier: Modifier = Modifier,
) {
    Row(
        modifier = modifier
            .fillMaxWidth()
            .padding(AragentSpacingTokens.lg),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(AragentSpacingTokens.md),
    ) {
        CircularProgressIndicator(modifier = Modifier.size(16.dp), strokeWidth = 2.dp)
        Text(
            text = label,
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
    }
}

/** Horizontally scrollable chip band; prevents single-Row overflow on phones. */
@Composable
fun ScrollableChipRow(
    modifier: Modifier = Modifier,
    content: @Composable RowScope.() -> Unit,
) {
    Row(
        modifier = modifier
            .fillMaxWidth()
            .horizontalScroll(rememberScrollState())
            .padding(horizontal = AragentSpacingTokens.lg),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(AragentSpacingTokens.sm),
        content = content,
    )
}
