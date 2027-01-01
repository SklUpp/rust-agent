package dev.aragent.core.ui

import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.animation.core.Spring
import androidx.compose.animation.core.animateDpAsState
import androidx.compose.animation.core.spring
import androidx.compose.foundation.background
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.RowScope
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.IntrinsicSize
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.Icon
import androidx.compose.material3.LocalContentColor
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.minimumInteractiveComponentSize
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Shape
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.Dp

/** Pill used for status, filters and metadata; one definition for all screens.
 *  [textStyle], [contentPadding] and [contentSpacing] default to the frozen
 *  pill geometry so existing callers render unchanged; wrappers with their
 *  own historical metrics (StatusPill, TimePill) pass theirs explicitly. */
@Composable
fun AragentPill(
    text: String,
    modifier: Modifier = Modifier,
    leading: (@Composable () -> Unit)? = null,
    trailing: (@Composable () -> Unit)? = null,
    container: Color = MaterialTheme.colorScheme.surfaceContainerHigh,
    contentColor: Color = MaterialTheme.colorScheme.onSurfaceVariant,
    onClick: (() -> Unit)? = null,
    textStyle: TextStyle = MaterialTheme.typography.labelMedium,
    contentPadding: PaddingValues = PaddingValues(
        horizontal = LocalAragentSpacingTokens.current.md,
        vertical = LocalAragentSpacingTokens.current.xs,
    ),
    contentSpacing: Dp = LocalAragentSpacingTokens.current.xs,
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
            .padding(contentPadding),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(contentSpacing),
    ) {
        leading?.invoke()
        Text(
            text = text,
            style = textStyle,
            color = contentColor,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
        trailing?.invoke()
    }
}

/**
 * Leading semantic stripe for a highlighted block: 3dp bar at the block's
 * start wall. Defaults to the rounded pill bar inset 4dp top/bottom
 * (diff rows, thinking header, session row); pass [verticalInset] = 0.dp
 * and [rounded] = false for the flush square bar (blockquote, terminal
 * user line). Drawn through the shared [verticalStripeRail] with the
 * non-transcript pill preset ([AragentDimens.stripePillWidth] wide,
 * half-width or zero corner radius); transcript rails (thinking/list) use
 * the same helper's 4dp/2dp defaults instead — see [verticalStripeRail].
 * Callers must bound the stripe's height by wrapping the containing
 * [Box]/[Row] in `height(IntrinsicSize.Max)` so [fillMaxHeight] spans the
 * sibling content height — without it a bounded Column gives the stripe
 * the full column height and a LazyColumn item collapses it to the 8dp
 * vertical padding. In an overlay [Box] align it `CenterStart` over
 * already-padded content inside an intrinsically-sized outer Box. Pass
 * [Color.Transparent] for neutral rows to keep alignment.
 */
@Composable
fun LeftStripe(
    color: Color,
    modifier: Modifier = Modifier,
    verticalInset: Dp = LocalAragentSpacingTokens.current.xs,
    rounded: Boolean = true,
) {
    val pillWidth = LocalAragentDimensTokens.current.stripePillWidth
    Box(
        modifier = modifier
            .width(pillWidth)
            .fillMaxHeight()
            .padding(vertical = verticalInset)
            .verticalStripeRail(
                color = color,
                width = pillWidth,
                cornerRadius = if (rounded) pillWidth * 0.5f else 0.dp,
            ),
    )
}

/** Container shape for a block carrying a leading stripe: while
 *  the stripe is [active] the start corners square off (0dp) so the
 *  stripe meets a flush wall, and the end corners keep [radius]; when
 *  inactive every corner is [radius]. The start corner animates
 *  between the two so toggling the stripe (e.g. a session row becoming
 *  current) squares/rounds smoothly. Apply at container [Surface]/
 *  clip sites whose content has a real leading stripe; inset stripe
 *  bars inside a row (thinking header) have no container shape and
 *  do not use this. Default [radius] is the card radius
 *  (`MaterialTheme.shapes.medium`/`small`, 14dp in [AragentTheme]). */
@Composable
fun stripeAwareShape(active: Boolean, radius: Dp = 14.dp): Shape {
    val start by animateDpAsState(
        targetValue = if (active) 0.dp else radius,
        animationSpec = spring(stiffness = Spring.StiffnessMediumLow),
        label = "stripe-corner",
    )
    return RoundedCornerShape(topStart = start, bottomStart = start, topEnd = radius, bottomEnd = radius)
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
            .size(LocalAragentSpacingTokens.current.sm)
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
                horizontal = LocalAragentSpacingTokens.current.lg,
                vertical = LocalAragentSpacingTokens.current.sm,
            ),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.sm),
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
 * trailing menu in callers. When [selectable] is set the row takes radio
 * semantics ([Role.RadioButton] + selected) driven by [Modifier.selectable]
 * instead of a plain button click.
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
    selectable: Boolean = false,
    enabled: Boolean = true,
    onClick: (() -> Unit)? = null,
    onLongClick: (() -> Unit)? = null,
    onClickLabel: String? = null,
    onLongClickLabel: String? = null,
) {
    val clickable = onClick != null || onLongClick != null
    // Selection is tonal only: the row tone steps up from the sheet/drawer
    // background and a leading stripe meets a square start wall
    // ([stripeAwareShape]); end corners stay rounded, no check/chevron/
    // badge marker is drawn.
    Box(modifier = modifier.fillMaxWidth().height(IntrinsicSize.Max)) {
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = LocalAragentDimensTokens.current.row)
            .clip(stripeAwareShape(selected))
            .background(
                if (selected) MaterialTheme.colorScheme.surfaceContainerHigh else Color.Transparent,
            )
            .then(
                when {
                    !clickable -> Modifier
                    selectable -> Modifier.selectable(
                        selected = selected,
                        enabled = enabled,
                        role = Role.RadioButton,
                        onClick = onClick ?: {},
                    )
                    else -> Modifier.combinedClickable(
                        enabled = enabled,
                        onClickLabel = onClickLabel,
                        onLongClickLabel = onLongClickLabel,
                        onClick = onClick ?: {},
                        onLongClick = onLongClick,
                    )
                },
            )
            .padding(
                horizontal = LocalAragentSpacingTokens.current.lg,
                vertical = LocalAragentSpacingTokens.current.sm,
            )
            .semantics {
                if (clickable) role = if (selectable) Role.RadioButton else Role.Button
                this.selected = selected
            },
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.md),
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
                    style = MaterialTheme.typography.labelSmall.tnum,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
        }
        trailing?.invoke(this)
    }
    if (selected) {
        LeftStripe(
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            modifier = Modifier.align(Alignment.CenterStart),
        )
    }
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
            .heightIn(min = LocalAragentDimensTokens.current.row)
            .minimumInteractiveComponentSize()
            .clip(MaterialTheme.shapes.medium)
            .combinedClickable(enabled = enabled, onClick = onClick)
            .padding(horizontal = LocalAragentSpacingTokens.current.lg, vertical = LocalAragentSpacingTokens.current.sm)
            .semantics { role = Role.Button },
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.md),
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
 * is capped at one line; [destructive] paints the label in error
 * (label keeps the error colour even while disabled, as the inline
 * delete row did). [textStyle] defaults to the inherited wrapper style
 * (DropdownMenuItem's labelLarge); pass it only to reproduce a call site
 * that set its label style explicitly.
 */
@Composable
fun AragentMenuItem(
    text: String,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
    enabled: Boolean = true,
    destructive: Boolean = false,
    textStyle: TextStyle? = null,
    leadingIcon: (@Composable () -> Unit)? = null,
) {
    DropdownMenuItem(
        modifier = modifier.clip(MaterialTheme.shapes.small),
        text = {
            val labelColor = when {
                destructive -> MaterialTheme.colorScheme.error
                enabled -> MaterialTheme.colorScheme.onSurface
                else -> MaterialTheme.colorScheme.onSurfaceVariant
            }
            if (textStyle == null) {
                Text(
                    text = text,
                    color = labelColor,
                    maxLines = 1,
                )
            } else {
                Text(
                    text = text,
                    style = textStyle,
                    color = labelColor,
                    maxLines = 1,
                )
            }
        },
        leadingIcon = leadingIcon,
        onClick = onClick,
        modifier = modifier,
        enabled = enabled,
    )
}

/**
 * Shared confirmation dialog over [AlertDialog]: title, body-medium text
 * (or a caller [content] slot replacing it, e.g. a rename text field),
 * and touch-target confirm/dismiss [TextButton]s. Defaults reproduce the
 * boilerplate this replaced pixel-identically; [confirmColor] null keeps
 * the default content color (pass error for destructive confirms).
 */
@Composable
fun AragentAlertDialog(
    title: String,
    onDismissRequest: () -> Unit,
    confirmLabel: String,
    onConfirm: () -> Unit,
    modifier: Modifier = Modifier,
    text: String? = null,
    content: (@Composable () -> Unit)? = null,
    confirmEnabled: Boolean = true,
    confirmColor: Color? = null,
    dismissLabel: String? = null,
    onDismiss: () -> Unit = onDismissRequest,
) {
    val buttonModifier = Modifier.heightIn(min = LocalAragentDimensTokens.current.touchTarget)
    AlertDialog(
        onDismissRequest = onDismissRequest,
        modifier = modifier,
        title = { Text(title) },
        text = {
            if (content != null) {
                content()
            } else if (text != null) {
                Text(
                    text = text,
                    style = MaterialTheme.typography.bodyMedium,
                )
            }
        },
        confirmButton = {
            TextButton(
                onClick = onConfirm,
                enabled = confirmEnabled,
                modifier = buttonModifier,
            ) {
                Text(
                    text = confirmLabel,
                    color = confirmColor ?: LocalContentColor.current,
                )
            }
        },
        dismissButton = if (dismissLabel != null) {
            {
                TextButton(
                    onClick = onDismiss,
                    modifier = buttonModifier,
                ) {
                    Text(dismissLabel)
                }
            }
        } else {
            null
        },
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
            .heightIn(min = LocalAragentDimensTokens.current.touchTarget)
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
                modifier = Modifier.size(LocalAragentDimensTokens.current.iconMd),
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
        color = MaterialTheme.colorScheme.surfaceContainer,
        contentColor = MaterialTheme.colorScheme.onSurface,
    ) {
        Box(modifier = Modifier.fillMaxWidth().height(IntrinsicSize.Max)) {
            LeftStripe(
                color = MaterialTheme.colorScheme.error,
                modifier = Modifier.align(Alignment.CenterStart),
            )
            Row(
                modifier = Modifier.padding(LocalAragentSpacingTokens.current.lg),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.sm),
            ) {
                Column(
                    modifier = Modifier.weight(1f),
                    verticalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.sm),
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
}

@Composable
fun LoadingRow(
    label: String = stringResource(R.string.loading),
    modifier: Modifier = Modifier,
) {
    Row(
        modifier = modifier
            .fillMaxWidth()
            .padding(LocalAragentSpacingTokens.current.lg),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.md),
    ) {
        CircularProgressIndicator(modifier = Modifier.size(LocalAragentDimensTokens.current.iconSmMd), strokeWidth = 2.dp)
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
            .padding(horizontal = LocalAragentSpacingTokens.current.lg),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.sm),
        content = content,
    )
}
