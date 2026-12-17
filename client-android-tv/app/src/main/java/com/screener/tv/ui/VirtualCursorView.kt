package com.screener.tv.ui

import android.content.Context
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.Paint
import android.graphics.Path
import android.util.AttributeSet
import android.view.View

class VirtualCursorView @JvmOverloads constructor(
    context: Context,
    attrs: AttributeSet? = null,
) : View(context, attrs) {

    private var normX: Float = 0.5f
    private var normY: Float = 0.5f
    private var leftPressed: Boolean = false
    private var rightPressed: Boolean = false

    private val fillPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        color = Color.WHITE
        style = Paint.Style.FILL
    }

    private val strokePaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        color = Color.parseColor("#0E0E10")
        style = Paint.Style.STROKE
        strokeWidth = 3.5f
        strokeJoin = Paint.Join.ROUND
    }

    private val clickRingPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.STROKE
        strokeWidth = 4f
    }

    private val arrowPath = Path()

    fun updateCursor(nx: Float, ny: Float, leftDown: Boolean, rightDown: Boolean) {
        normX = nx.coerceIn(0f, 1f)
        normY = ny.coerceIn(0f, 1f)
        leftPressed = leftDown
        rightPressed = rightDown
        invalidate()
    }

    override fun onDraw(canvas: Canvas) {
        super.onDraw(canvas)
        if (visibility != VISIBLE || width <= 0 || height <= 0) return

        val x = normX * width
        val y = normY * height

        if (leftPressed || rightPressed) {
            clickRingPaint.color = if (leftPressed) {
                Color.parseColor("#F5F5F7")
            } else {
                Color.parseColor("#FF2D20")
            }
            canvas.drawCircle(x, y, 18f, clickRingPaint)
        }

        // Flecha nítida estilo puntero de escritorio, claramente visible a distancia en TV 4K
        val scale = (height / 1080f).coerceIn(0.8f, 2.0f) * 1.35f
        arrowPath.reset()
        arrowPath.moveTo(x, y)
        arrowPath.lineTo(x, y + 26f * scale)
        arrowPath.lineTo(x + 7f * scale, y + 20f * scale)
        arrowPath.lineTo(x + 12f * scale, y + 30f * scale)
        arrowPath.lineTo(x + 16.5f * scale, y + 28f * scale)
        arrowPath.lineTo(x + 11.5f * scale, y + 18.5f * scale)
        arrowPath.lineTo(x + 20f * scale, y + 18.5f * scale)
        arrowPath.close()

        fillPaint.color = when {
            leftPressed -> Color.parseColor("#E4E4E7")
            rightPressed -> Color.parseColor("#FECACA")
            else -> Color.WHITE
        }
        canvas.drawPath(arrowPath, fillPaint)
        canvas.drawPath(arrowPath, strokePaint)
    }
}
