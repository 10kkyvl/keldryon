using System;
using System.Threading;
using UnityEngine;

namespace Keldryon.Samples
{
    public sealed class SparksScene : MonoBehaviour
    {
        [SerializeField] private int port = 8031;

        private async void Start()
        {
            // Capture before the first await. Never look up a member after scene teardown.
            var destroyed = destroyCancellationToken;
            using var lifetime = CancellationTokenSource.CreateLinkedTokenSource(destroyed);
            lifetime.CancelAfter(TimeSpan.FromSeconds(35));
            try
            {
                var result = await Sparks.PlayAsync(port, lifetime.Token);
                lifetime.Token.ThrowIfCancellationRequested();
                gameObject.name = $"Sparks v{result.Version} won";
                Debug.Log(gameObject.name);
            }
            catch (OperationCanceledException)
            {
                if (!destroyed.IsCancellationRequested) Debug.LogWarning("Sparks timed out.");
            }
            catch (Exception)
            {
                if (!destroyed.IsCancellationRequested) Debug.LogError("Sparks failed. Restart the local drill.");
            }
        }
    }
}
